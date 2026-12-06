#![allow(dead_code)]
use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"DMPC";
const VERSION: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClusterVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    pub color: [u8; 4],
    pub surface: [u8; 4],
}

#[derive(Clone)]
pub struct ClusterMaterialDesc {
    pub page_uri: String,
    pub mask: bool,
    pub double_sided: bool,
    pub depth_bias: i32,
    pub macro_start: u32,
    pub macro_count: u32,
}

#[derive(Clone, Copy)]
pub struct VisWordMask {
    pub word: u16,
    pub _pad: u16,
    pub mask: u32,
}

#[derive(Clone, Copy)]
pub struct ClusterMacroBlock {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub cluster_start: u32,
    pub cluster_count: u32,
    pub vis_start: u32,
    pub vis_count: u32,
}

#[derive(Clone, Copy)]
pub struct ClusterEntry {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub lod0_first: u32,
    pub lod0_count: u32,
    pub lod1_first: u32,
    pub lod1_count: u32,
    pub vis_start: u32,
    pub vis_count: u32,
}

pub struct PreviewClustersArchive {
    pub materials: Vec<ClusterMaterialDesc>,
    pub macro_blocks: Vec<ClusterMacroBlock>,
    pub clusters: Vec<ClusterEntry>,
    pub vis_masks: Vec<VisWordMask>,
    pub vertices: Vec<ClusterVertex>,
    pub indices: Vec<u32>,
}

fn write_f32_3<W: Write>(w: &mut W, v: [f32; 3]) -> io::Result<()> {
    for f in v {
        w.write_all(&f.to_le_bytes())?;
    }
    Ok(())
}

fn read_f32_3(b: &[u8]) -> [f32; 3] {
    [
        f32::from_le_bytes(b[0..4].try_into().unwrap()),
        f32::from_le_bytes(b[4..8].try_into().unwrap()),
        f32::from_le_bytes(b[8..12].try_into().unwrap()),
    ]
}

fn read_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[0..4].try_into().unwrap())
}

pub struct PreviewClustersRaw {
    pub materials: Vec<ClusterMaterialDesc>,
    pub macro_blocks: Vec<ClusterMacroBlock>,
    pub clusters: Vec<ClusterEntry>,
    pub vis_masks: Vec<VisWordMask>,
    pub vertex_bytes: Vec<u8>,
    pub index_bytes: Vec<u8>,
}

impl PreviewClustersArchive {
    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&(self.materials.len() as u32).to_le_bytes())?;
        w.write_all(&(self.macro_blocks.len() as u32).to_le_bytes())?;
        w.write_all(&(self.clusters.len() as u32).to_le_bytes())?;
        w.write_all(&(self.vis_masks.len() as u32).to_le_bytes())?;
        w.write_all(&(self.vertices.len() as u32).to_le_bytes())?;
        w.write_all(&(self.indices.len() as u32).to_le_bytes())?;

        for m in &self.materials {
            let bytes = m.page_uri.as_bytes();
            w.write_all(&(bytes.len() as u32).to_le_bytes())?;
            w.write_all(bytes)?;
            w.write_all(&[m.mask as u8, m.double_sided as u8, 0, 0])?;
            w.write_all(&m.depth_bias.to_le_bytes())?;
            w.write_all(&m.macro_start.to_le_bytes())?;
            w.write_all(&m.macro_count.to_le_bytes())?;
        }
        for mb in &self.macro_blocks {
            write_f32_3(w, mb.min)?;
            write_f32_3(w, mb.max)?;
            w.write_all(&mb.cluster_start.to_le_bytes())?;
            w.write_all(&mb.cluster_count.to_le_bytes())?;
            w.write_all(&mb.vis_start.to_le_bytes())?;
            w.write_all(&mb.vis_count.to_le_bytes())?;
        }
        for c in &self.clusters {
            write_f32_3(w, c.min)?;
            write_f32_3(w, c.max)?;
            w.write_all(&c.lod0_first.to_le_bytes())?;
            w.write_all(&c.lod0_count.to_le_bytes())?;
            w.write_all(&c.lod1_first.to_le_bytes())?;
            w.write_all(&c.lod1_count.to_le_bytes())?;
            w.write_all(&c.vis_start.to_le_bytes())?;
            w.write_all(&c.vis_count.to_le_bytes())?;
        }
        for vw in &self.vis_masks {
            w.write_all(&vw.word.to_le_bytes())?;
            w.write_all(&vw._pad.to_le_bytes())?;
            w.write_all(&vw.mask.to_le_bytes())?;
        }
        for v in &self.vertices {
            write_f32_3(w, v.position)?;
            write_f32_3(w, v.normal)?;
            for f in v.uv0 {
                w.write_all(&f.to_le_bytes())?;
            }
            for f in v.uv1 {
                w.write_all(&f.to_le_bytes())?;
            }
            w.write_all(&v.color)?;
            w.write_all(&v.surface)?;
        }
        for &idx in &self.indices {
            w.write_all(&idx.to_le_bytes())?;
        }
        Ok(())
    }

    pub fn read_raw_from<R: Read>(r: &mut R) -> io::Result<PreviewClustersRaw> {
        let mut hdr = [0u8; 32];
        r.read_exact(&mut hdr)?;
        if &hdr[0..4] != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid clusters magic",
            ));
        }
        let ver = read_u32(&hdr[4..8]);
        if ver != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unsupported clusters version",
            ));
        }
        let mat_cnt = read_u32(&hdr[8..12]) as usize;
        let macro_cnt = read_u32(&hdr[12..16]) as usize;
        let cluster_cnt = read_u32(&hdr[16..20]) as usize;
        let vis_cnt = read_u32(&hdr[20..24]) as usize;
        let vert_cnt = read_u32(&hdr[24..28]) as usize;
        let idx_cnt = read_u32(&hdr[28..32]) as usize;

        let mut materials = Vec::with_capacity(mat_cnt);
        for _ in 0..mat_cnt {
            let mut lbuf = [0u8; 4];
            r.read_exact(&mut lbuf)?;
            let len = read_u32(&lbuf) as usize;
            let mut sbuf = vec![0u8; len];
            r.read_exact(&mut sbuf)?;
            let page_uri = String::from_utf8(sbuf)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let mut tail = [0u8; 16];
            r.read_exact(&mut tail)?;
            materials.push(ClusterMaterialDesc {
                page_uri,
                mask: tail[0] != 0,
                double_sided: tail[1] != 0,
                depth_bias: i32::from_le_bytes(tail[4..8].try_into().unwrap()),
                macro_start: read_u32(&tail[8..12]),
                macro_count: read_u32(&tail[12..16]),
            });
        }

        let mut mbuf = vec![0u8; macro_cnt * 40];
        r.read_exact(&mut mbuf)?;
        let macro_blocks = mbuf
            .chunks_exact(40)
            .map(|c| ClusterMacroBlock {
                min: read_f32_3(&c[0..12]),
                max: read_f32_3(&c[12..24]),
                cluster_start: read_u32(&c[24..28]),
                cluster_count: read_u32(&c[28..32]),
                vis_start: read_u32(&c[32..36]),
                vis_count: read_u32(&c[36..40]),
            })
            .collect();

        let mut cbuf = vec![0u8; cluster_cnt * 48];
        r.read_exact(&mut cbuf)?;
        let clusters = cbuf
            .chunks_exact(48)
            .map(|c| ClusterEntry {
                min: read_f32_3(&c[0..12]),
                max: read_f32_3(&c[12..24]),
                lod0_first: read_u32(&c[24..28]),
                lod0_count: read_u32(&c[28..32]),
                lod1_first: read_u32(&c[32..36]),
                lod1_count: read_u32(&c[36..40]),
                vis_start: read_u32(&c[40..44]),
                vis_count: read_u32(&c[44..48]),
            })
            .collect();

        let mut vbuf = vec![0u8; vis_cnt * 8];
        r.read_exact(&mut vbuf)?;
        let vis_masks = vbuf
            .chunks_exact(8)
            .map(|c| VisWordMask {
                word: u16::from_le_bytes(c[0..2].try_into().unwrap()),
                _pad: u16::from_le_bytes(c[2..4].try_into().unwrap()),
                mask: read_u32(&c[4..8]),
            })
            .collect();

        let mut vertex_bytes = vec![0u8; vert_cnt * 48];
        r.read_exact(&mut vertex_bytes)?;

        let mut index_bytes = vec![0u8; idx_cnt * 4];
        r.read_exact(&mut index_bytes)?;

        Ok(PreviewClustersRaw {
            materials,
            macro_blocks,
            clusters,
            vis_masks,
            vertex_bytes,
            index_bytes,
        })
    }

    pub fn read_from<R: Read>(r: &mut R) -> io::Result<Self> {
        let mut hdr = [0u8; 32];
        r.read_exact(&mut hdr)?;
        if &hdr[0..4] != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid clusters magic",
            ));
        }
        let ver = read_u32(&hdr[4..8]);
        if ver != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unsupported clusters version",
            ));
        }
        let mat_cnt = read_u32(&hdr[8..12]) as usize;
        let macro_cnt = read_u32(&hdr[12..16]) as usize;
        let cluster_cnt = read_u32(&hdr[16..20]) as usize;
        let vis_cnt = read_u32(&hdr[20..24]) as usize;
        let vert_cnt = read_u32(&hdr[24..28]) as usize;
        let idx_cnt = read_u32(&hdr[28..32]) as usize;

        let mut materials = Vec::with_capacity(mat_cnt);
        for _ in 0..mat_cnt {
            let mut lbuf = [0u8; 4];
            r.read_exact(&mut lbuf)?;
            let len = read_u32(&lbuf) as usize;
            let mut sbuf = vec![0u8; len];
            r.read_exact(&mut sbuf)?;
            let page_uri = String::from_utf8(sbuf)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let mut tail = [0u8; 16];
            r.read_exact(&mut tail)?;
            materials.push(ClusterMaterialDesc {
                page_uri,
                mask: tail[0] != 0,
                double_sided: tail[1] != 0,
                depth_bias: i32::from_le_bytes(tail[4..8].try_into().unwrap()),
                macro_start: read_u32(&tail[8..12]),
                macro_count: read_u32(&tail[12..16]),
            });
        }

        let mut mbuf = vec![0u8; macro_cnt * 40];
        r.read_exact(&mut mbuf)?;
        let macro_blocks = mbuf
            .chunks_exact(40)
            .map(|c| ClusterMacroBlock {
                min: read_f32_3(&c[0..12]),
                max: read_f32_3(&c[12..24]),
                cluster_start: read_u32(&c[24..28]),
                cluster_count: read_u32(&c[28..32]),
                vis_start: read_u32(&c[32..36]),
                vis_count: read_u32(&c[36..40]),
            })
            .collect();

        let mut cbuf = vec![0u8; cluster_cnt * 48];
        r.read_exact(&mut cbuf)?;
        let clusters = cbuf
            .chunks_exact(48)
            .map(|c| ClusterEntry {
                min: read_f32_3(&c[0..12]),
                max: read_f32_3(&c[12..24]),
                lod0_first: read_u32(&c[24..28]),
                lod0_count: read_u32(&c[28..32]),
                lod1_first: read_u32(&c[32..36]),
                lod1_count: read_u32(&c[36..40]),
                vis_start: read_u32(&c[40..44]),
                vis_count: read_u32(&c[44..48]),
            })
            .collect();

        let mut vbuf = vec![0u8; vis_cnt * 8];
        r.read_exact(&mut vbuf)?;
        let vis_masks = vbuf
            .chunks_exact(8)
            .map(|c| VisWordMask {
                word: u16::from_le_bytes(c[0..2].try_into().unwrap()),
                _pad: u16::from_le_bytes(c[2..4].try_into().unwrap()),
                mask: read_u32(&c[4..8]),
            })
            .collect();

        let mut vert_bytes = vec![0u8; vert_cnt * 48];
        r.read_exact(&mut vert_bytes)?;
        let vertices = vert_bytes
            .chunks_exact(48)
            .map(|c| ClusterVertex {
                position: read_f32_3(&c[0..12]),
                normal: read_f32_3(&c[12..24]),
                uv0: [
                    f32::from_le_bytes(c[24..28].try_into().unwrap()),
                    f32::from_le_bytes(c[28..32].try_into().unwrap()),
                ],
                uv1: [
                    f32::from_le_bytes(c[32..36].try_into().unwrap()),
                    f32::from_le_bytes(c[36..40].try_into().unwrap()),
                ],
                color: c[40..44].try_into().unwrap(),
                surface: c[44..48].try_into().unwrap(),
            })
            .collect();

        let mut ibuf = vec![0u8; idx_cnt * 4];
        r.read_exact(&mut ibuf)?;
        let indices = ibuf.chunks_exact(4).map(read_u32).collect();

        Ok(Self {
            materials,
            macro_blocks,
            clusters,
            vis_masks,
            vertices,
            indices,
        })
    }
}
