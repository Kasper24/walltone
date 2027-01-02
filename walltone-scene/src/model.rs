//! Reads `.mdl` models: meshes, and for moving characters their bones and animations.
//!
//! The layout was worked out from the files themselves and checked by reading them to the last
//! byte. Version 26 is the one version known to exist that isn't covered.

use crate::bytes::{Reader, f32s};
use crate::{Error, Result};

const NEWEST: u32 = 23;

#[derive(Debug, Default)]
pub struct Model {
    pub meshes: Vec<Mesh>,
    pub bones: Vec<Bone>,
    /// Places other layers can be fixed to.
    pub attachments: Vec<Attachment>,
    pub animations: Vec<Animation>,
}

#[derive(Debug, Default)]
pub struct Mesh {
    pub materials: Vec<String>,
    pub layout: VertexLayout,
    /// Vertices, packed as `layout` says.
    pub vertices: Vec<u8>,
    /// Corners of triangles.
    pub indices: Vec<u32>,
    /// Parts that are drawn one after another, for characters whose limbs change order.
    pub parts: Vec<Part>,
}

impl Mesh {
    /// Whether it can show a picture.
    pub fn has_picture(&self) -> bool {
        let needed = VertexLayout::POSITION | VertexLayout::TEXCOORD;
        self.layout.0 & needed == needed
    }

    pub fn has_bones(&self) -> bool {
        let needed = VertexLayout::BONES | VertexLayout::WEIGHTS;
        self.layout.0 & needed == needed
    }
}

/// A run of `indices`.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub id: u32,
    pub start: u32,
    pub count: u32,
}

/// Which values every vertex has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VertexLayout(pub u32);

/// Values in the order they're stored, with their size in bytes.
const VALUES: [(u32, u32); 28] = [
    (VertexLayout::POSITION, 12),
    (0x1_0000, 16),
    (0x200_0000, 12),
    (VertexLayout::NORMAL, 12),
    (VertexLayout::TANGENT, 16),
    (VertexLayout::BONES, 16),
    (VertexLayout::WEIGHTS, 16),
    (0x400_0000, 8),
    (VertexLayout::TEXCOORD, 8),
    (0x10, 12),
    (0x20, 16),
    (0x40, 8),
    (0x80, 12),
    (0x100, 16),
    (0x200, 8),
    (0x400, 12),
    (0x800, 16),
    (0x1000, 8),
    (0x2000, 12),
    (0x4000, 16),
    (0x2_0000, 8),
    (0x4_0000, 12),
    (0x8_0000, 16),
    (0x10_0000, 8),
    (0x20_0000, 12),
    (0x40_0000, 16),
    (0x8000, 16),
    (0x800_0000, 4),
];

impl VertexLayout {
    pub const POSITION: u32 = 0x1;
    pub const NORMAL: u32 = 0x2;
    pub const TANGENT: u32 = 0x4;
    pub const TEXCOORD: u32 = 0x8;
    /// Four whole numbers: the bones a vertex follows.
    pub const BONES: u32 = 0x80_0000;
    /// Four fractions: how much it follows each of them.
    pub const WEIGHTS: u32 = 0x100_0000;

    fn present(self) -> impl Iterator<Item = (u32, u32)> {
        VALUES.into_iter().filter(move |(bit, _)| self.0 & bit != 0)
    }

    /// Bytes per vertex.
    pub fn stride(self) -> u32 {
        self.present().map(|(_, size)| size).sum()
    }

    /// Where a value starts within a vertex.
    pub fn offset(self, value: u32) -> Option<u32> {
        let before = self.present().take_while(|&(bit, _)| bit != value);
        (self.0 & value != 0).then(|| before.map(|(_, size)| size).sum())
    }
}

#[derive(Debug)]
pub struct Bone {
    pub name: String,
    /// Always earlier in the list.
    pub parent: Option<usize>,
    /// Place relative to the parent, a 4 by 4 matrix by columns.
    pub place: [f32; 16],
    /// Settings for bones that swing by themselves, as JSON.
    pub physics: String,
}

#[derive(Debug)]
pub struct Attachment {
    pub name: String,
    pub bone: usize,
    pub place: [f32; 16],
}

#[derive(Debug)]
pub struct Animation {
    pub id: u64,
    pub name: String,
    /// `loop`, `mirror` or `single`.
    pub mode: String,
    pub fps: f32,
    /// Length in frames.
    pub length: u32,
    /// For each bone a pose per frame.
    pub bones: Vec<Vec<Pose>>,
    /// For each bone how visible it is in each frame. Empty when it never changes.
    pub opacity: Vec<Vec<f32>>,
    /// Frames that tell scripts something.
    pub events: Vec<(u32, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}

const POSE_BYTES: usize = 36;

impl Model {
    pub fn read(data: &[u8]) -> Result<Self> {
        let r = &mut Reader::new(data);
        let version = r.version("MDLV")?;
        if version > NEWEST {
            return Err(Error::new(format!("model version {version} is too new")));
        }
        let layout = VertexLayout(r.u32()?);
        let materials = r.count(1)?;
        let count = r.count(1)?;
        let mut model = Model::default();
        for _ in 0..count {
            model.meshes.push(mesh(r, version, layout, materials)?);
        }
        if version >= 13 {
            model.sections(r)?;
        }
        Ok(model)
    }

    fn sections(&mut self, r: &mut Reader) -> Result<()> {
        let mut helpers = 0;
        loop {
            let tag = r.text()?;
            if tag.is_empty() {
                return Ok(());
            }
            let (name, version) = tag.split_at_checked(4).unwrap_or((&tag, ""));
            let version = version.parse().unwrap_or(0);
            let end = r.u32()? as usize;
            match name {
                "MDLS" => (self.bones, helpers) = bones(r, version)?,
                "MDLA" => {
                    let count = r.count(32)?;
                    for _ in 0..count {
                        self.animations.push(self.animation(r, version, helpers)?);
                    }
                }
                "MDAT" => self.attachments = self.read_attachments(r)?,
                // Morph shapes and resting places, which nothing draws yet.
                _ => {}
            }
            r.skip_to(end)?;
        }
    }

    fn read_attachments(&self, r: &mut Reader) -> Result<Vec<Attachment>> {
        let one = |r: &mut Reader| {
            let bone = usize::from(r.u16()?);
            Ok(Attachment { bone, name: r.text()?, place: r.f32s()? })
        };
        let all: Vec<Attachment> = (0..r.u16()?).map(|_| one(r)).collect::<Result<_>>()?;
        Ok(all.into_iter().filter(|a| a.bone < self.bones.len()).collect())
    }

    fn animation(&self, r: &mut Reader, version: u32, helpers: usize) -> Result<Animation> {
        let (id, name, mode) = (r.u64()?, r.text()?, r.text()?);
        let (fps, length, flags) = (r.f32()?, r.u32()?, r.u32()?);
        if r.u32()? as usize != self.bones.len() {
            return Err(Error::new(format!("animation {name:?} is for other bones")));
        }
        let mut bones = Vec::with_capacity(self.bones.len());
        for _ in &self.bones {
            bones.push(track(r)?.as_chunks::<POSE_BYTES>().0.iter().map(pose).collect());
        }
        let mut opacity = Vec::new();
        if version >= 2 {
            for _ in 0..helpers {
                track(r)?;
            }
        }
        if version >= 3 {
            for _ in 0..r.count(8)? {
                track(r)?;
            }
            if r.u8()? != 0 {
                for _ in &self.bones {
                    opacity.push(f32s(track(r)?));
                }
            }
        }
        if version >= 4 && r.u8()? != 0 {
            self.morph_tracks(r)?;
        }
        if version >= 5 {
            let _box = r.f32s::<6>()?;
        }
        if version >= 6 && r.u8()? != 0 {
            for _ in &self.bones {
                track(r)?;
            }
        }
        if flags & 1 != 0 {
            r.take(18)?;
        }
        let events = r.count(5)?;
        let events = (0..events).map(|_| Ok((r.u32()?, r.text()?))).collect::<Result<_>>()?;
        if version >= 7 {
            for _ in 0..r.count(12)? {
                r.take(8)?;
                r.blob()?;
            }
        }
        Ok(Animation { id, name, mode, fps, length, bones, opacity, events })
    }
    fn morph_tracks(&self, r: &mut Reader) -> Result<()> {
        for _ in &self.meshes {
            if r.u32()? & 1 != 0 {
                r.u32()?;
                for _ in 0..r.u16()? {
                    r.u16()?;
                    r.blob()?;
                }
            }
        }
        Ok(())
    }
}

/// One value per frame, after a number that is always zero.
fn track<'a>(r: &mut Reader<'a>) -> Result<&'a [u8]> {
    r.u32()?;
    r.blob()
}

fn pose(bytes: &[u8; POSE_BYTES]) -> Pose {
    let v = f32s(bytes);
    let three = |at: usize| [v[at], v[at + 1], v[at + 2]];
    Pose { position: three(0), rotation: three(3), scale: three(6) }
}

fn mesh(r: &mut Reader, version: u32, layout: VertexLayout, materials: usize) -> Result<Mesh> {
    let materials = (0..materials).map(|_| r.text()).collect::<Result<_>>()?;
    let flags = if version >= 4 { r.u32()? } else { 0 };
    if flags & 2 != 0 {
        r.u32()?;
    }
    if version >= 17 {
        let _box = r.f32s::<6>()?;
    }
    let layout = if version >= 15 { VertexLayout(r.u32()?) } else { layout };
    let vertices = r.blob()?.to_vec();
    let stride = layout.stride() as usize;
    if stride == 0 || vertices.len() % stride != 0 {
        return Err(Error::new(format!("unknown vertex layout {:#x}", layout.0)));
    }
    let indices: Vec<u32> = match (r.blob()?, flags & 1 != 0) {
        (b, true) => b.as_chunks().0.iter().map(|i| u32::from_le_bytes(*i)).collect(),
        (b, false) => b.as_chunks().0.iter().map(|i| u16::from_le_bytes(*i).into()).collect(),
    };
    if indices.iter().any(|&i| i as usize >= vertices.len() / stride) {
        return Err(Error::new("a triangle uses a vertex that isn't there"));
    }
    let mut parts = Vec::new();
    if version >= 21 {
        if r.u8()? != 0 {
            r.u32()?;
            r.blob()?;
        }
        if r.u8()? != 0 {
            let number = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            let part = |b: &[u8; 16]| {
                let [id, start, count] = [&b[..4], &b[4..8], &b[8..12]].map(number);
                Part { id, start, count }
            };
            parts = r.blob()?.as_chunks().0.iter().map(part).collect();
        }
    }
    if version >= 23 {
        for _ in 0..r.count(21)? {
            r.u64()?;
            r.text()?;
            r.u32()?;
            for _ in 0..2 {
                let len = r.count(4)?;
                r.take(len * 4)?;
            }
        }
    }
    Ok(Mesh { materials, layout, vertices, indices, parts })
}

/// The bones, and how many helpers with animations of their own follow them.
fn bones(r: &mut Reader, version: u32) -> Result<(Vec<Bone>, usize)> {
    let count = r.count(78)?;
    let mut bones = Vec::with_capacity(count);
    for i in 0..count {
        let (name, _flags, parent) = (r.text()?, r.u32()?, r.i32()?);
        let parent = usize::try_from(parent).ok();
        if parent.is_some_and(|p| p >= i) {
            return Err(Error::new(format!("bone {name:?} comes before its parent")));
        }
        if r.u32()? != 64 {
            return Err(Error::new(format!("bone {name:?} has an unknown matrix")));
        }
        bones.push(Bone { name, parent, place: r.f32s()?, physics: r.text()? });
    }
    let helpers = if version >= 2 { r.u16()?.into() } else { 0 };
    Ok((bones, helpers))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct File(Vec<u8>);

    impl File {
        fn text(mut self, s: &str) -> Self {
            self.0.extend(s.as_bytes());
            self.0.push(0);
            self
        }

        fn n(mut self, values: &[u32]) -> Self {
            values.iter().for_each(|v| self.0.extend(v.to_le_bytes()));
            self
        }

        fn f(mut self, values: &[f32]) -> Self {
            values.iter().for_each(|v| self.0.extend(v.to_le_bytes()));
            self
        }

        /// A section with its end written in front.
        fn section(self, tag: &str, body: File) -> Self {
            let mut f = self.text(tag);
            let end = f.0.len() + 4 + body.0.len();
            f = f.n(&[end as u32]);
            f.0.extend(body.0);
            f
        }
    }

    /// One triangle that follows one bone, moved over two frames.
    fn character() -> Vec<u8> {
        let layout = VertexLayout::POSITION | VertexLayout::TEXCOORD;
        let mut f = File::default().text("MDLV0013").n(&[layout, 1, 1]);
        f = f.text("materials/a.json").n(&[0, 60]).f(&[0.5; 15]).n(&[6]);
        f.0.extend([0, 0, 1, 0, 2, 0]);
        let bones = File::default().n(&[1]).text("root").n(&[1, u32::MAX, 64]).f(&[1.0; 16]);
        let poses = [[1.0f32; 9], [2.0; 9]].concat();
        let moves = File::default().n(&[1, 7, 0]).text("walk").text("loop").f(&[30.0]);
        let moves = moves.n(&[1, 0, 1, 0, 72]).f(&poses).n(&[0]);
        f.section("MDLS0001", bones.text("")).section("MDLA0001", moves).text("").0
    }

    #[test]
    fn reads_a_moving_character() {
        let m = Model::read(&character()).unwrap();
        assert_eq!(m.meshes[0].indices, [0, 1, 2]);
        assert_eq!(m.meshes[0].materials, ["materials/a.json"]);
        assert_eq!((m.bones[0].name.as_str(), m.bones[0].parent), ("root", None));
        let a = &m.animations[0];
        assert_eq!((a.id, a.name.as_str(), a.mode.as_str(), a.fps), (7, "walk", "loop", 30.0));
        assert_eq!(a.bones[0][1].scale, [2.0; 3]);
    }

    #[test]
    fn a_cut_off_file_is_an_error() {
        let whole = character();
        for len in 0..whole.len() {
            assert!(Model::read(&whole[..len]).is_err(), "{len} bytes");
        }
    }

    #[test]
    fn knows_where_values_are() {
        let layout = VertexLayout(0x180_0009);
        assert_eq!(layout.stride(), 52);
        assert_eq!(layout.offset(VertexLayout::BONES), Some(12));
        assert_eq!(layout.offset(VertexLayout::TEXCOORD), Some(44));
        assert_eq!(layout.offset(VertexLayout::NORMAL), None);
    }
}
