const ATLAS_COLS: u32 = 4u;
const ATLAS_ROWS: u32 = 3u;
const HIZ_TILE_W: u32 = 256u;
const HIZ_TILE_H: u32 = 128u;
const HIZ_MAX_MIP: u32 = 6u;

struct HizParams {
    candidate_count: u32,
    num_clusters: u32,
    effective_mask: u32,
    reset_mask: u32,
    tile_w: u32,
    tile_h: u32,
    _pad0: u32,
    _pad1: u32,
    slot_clip: array<mat4x4<f32>, 12>,
};

struct ClusterCandidate {
    min_pos: vec3<f32>,
    slot_id: u32,
    max_pos: vec3<f32>,
    cluster_id: u32,
    index_count: u32,
    first_index: u32,
    base_vertex: i32,
    batch_id: u32,
};

struct DrawIndexedIndirect {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

#ifdef HIZ_PASS1
// --- Pass 1: compact indirect draws for clusters visible on the previous frame (or reset slots). ---

@group(0) @binding(0) var<uniform> p1_params: HizParams;
@group(0) @binding(1) var<storage, read> p1_candidates: array<ClusterCandidate>;
@group(0) @binding(2) var<storage, read> p1_vis: array<u32>;
@group(0) @binding(3) var<storage, read> p1_batch_bases: array<u32>;
@group(0) @binding(4) var<storage, read_write> p1_counts: array<atomic<u32>>;
@group(0) @binding(5) var<storage, read_write> p1_indirect: array<DrawIndexedIndirect>;

@compute @workgroup_size(64)
fn hiz_cull_pass1(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= p1_params.candidate_count) {
        return;
    }
    let c = p1_candidates[i];
    let vis_idx = c.slot_id * p1_params.num_clusters + c.cluster_id;
    let reset = ((p1_params.reset_mask >> c.slot_id) & 1u) != 0u;
    let was_vis = select(p1_vis[vis_idx], 1u, reset);
    if (was_vis != 0u) {
        let dst = p1_batch_bases[c.batch_id] + atomicAdd(&p1_counts[c.batch_id], 1u);
        p1_indirect[dst] = DrawIndexedIndirect(c.index_count, 1u, c.first_index, c.base_vertex, 0u);
    }
}
#endif

#ifdef HIZ_BUILD_0_3
// --- Pass A: Build Hi-Z mips 0..3 (256x128 -> 32x16 per tile) in ONE shared-memory SPD pass. ---
// Every 8x8 workgroup covers strictly one tile (256 and 128 are multiples of 8), so inactive-tile
// early return is workgroup-uniform and safe before workgroupBarrier().

@group(0) @binding(0) var<uniform> m0_params: HizParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var hiz_mip0_out: texture_storage_2d<r32float, write>;
@group(0) @binding(3) var hiz_mip1_out: texture_storage_2d<r32float, write>;
@group(0) @binding(4) var hiz_mip2_out: texture_storage_2d<r32float, write>;
@group(0) @binding(5) var hiz_mip3_out: texture_storage_2d<r32float, write>;

var<workgroup> spd_0_3: array<f32, 64>;

@compute @workgroup_size(8, 8, 1)
fn hiz_build_mips_0_3(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(workgroup_id) wid: vec3<u32>,
) {
    let col = wid.x / (HIZ_TILE_W / 8u);
    let row = wid.y / (HIZ_TILE_H / 8u);
    let slot = row * ATLAS_COLS + col;
    if (((m0_params.effective_mask >> slot) & 1u) == 0u) {
        return;
    }
    let tx = gid.x - col * HIZ_TILE_W;
    let ty = gid.y - row * HIZ_TILE_H;
    let tile_w = m0_params.tile_w;
    let tile_h = m0_params.tile_h;

    let x0 = (tx * tile_w) / HIZ_TILE_W;
    let x1 = min(((tx + 1u) * tile_w + HIZ_TILE_W - 1u) / HIZ_TILE_W, tile_w);
    let y0 = (ty * tile_h) / HIZ_TILE_H;
    let y1 = min(((ty + 1u) * tile_h + HIZ_TILE_H - 1u) / HIZ_TILE_H, tile_h);

    let tile_ox = col * tile_w;
    let tile_oy = row * tile_h;

    var min_d = 1.0;
    for (var y = y0; y < y1; y = y + 1u) {
        for (var x = x0; x < x1; x = x + 1u) {
            let d = textureLoad(depth_tex, vec2<i32>(i32(tile_ox + x), i32(tile_oy + y)), 0);
            min_d = min(min_d, d);
        }
    }
    textureStore(hiz_mip0_out, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(min_d, 0.0, 0.0, 0.0));
    spd_0_3[lid.y * 8u + lid.x] = min_d;
    workgroupBarrier();

    // Mip 1 (4x4 per workgroup)
    if (lid.x < 4u && lid.y < 4u) {
        let sx = lid.x * 2u;
        let sy = lid.y * 2u;
        let d = min(
            min(spd_0_3[sy * 8u + sx], spd_0_3[sy * 8u + sx + 1u]),
            min(spd_0_3[(sy + 1u) * 8u + sx], spd_0_3[(sy + 1u) * 8u + sx + 1u]),
        );
        textureStore(
            hiz_mip1_out,
            vec2<i32>(i32(wid.x * 4u + lid.x), i32(wid.y * 4u + lid.y)),
            vec4<f32>(d, 0.0, 0.0, 0.0),
        );
        spd_0_3[lid.y * 4u + lid.x] = d;
    }
    workgroupBarrier();

    // Mip 2 (2x2 per workgroup)
    if (lid.x < 2u && lid.y < 2u) {
        let sx = lid.x * 2u;
        let sy = lid.y * 2u;
        let d = min(
            min(spd_0_3[sy * 4u + sx], spd_0_3[sy * 4u + sx + 1u]),
            min(spd_0_3[(sy + 1u) * 4u + sx], spd_0_3[(sy + 1u) * 4u + sx + 1u]),
        );
        textureStore(
            hiz_mip2_out,
            vec2<i32>(i32(wid.x * 2u + lid.x), i32(wid.y * 2u + lid.y)),
            vec4<f32>(d, 0.0, 0.0, 0.0),
        );
        spd_0_3[lid.y * 2u + lid.x] = d;
    }
    workgroupBarrier();

    // Mip 3 (1x1 per workgroup)
    if (lid.x == 0u && lid.y == 0u) {
        let d = min(min(spd_0_3[0], spd_0_3[1]), min(spd_0_3[2], spd_0_3[3]));
        textureStore(hiz_mip3_out, vec2<i32>(i32(wid.x), i32(wid.y)), vec4<f32>(d, 0.0, 0.0, 0.0));
    }
}
#endif

#ifdef HIZ_BUILD_4_6
// --- Pass B: Build Hi-Z mips 4..6 (16x8 -> 4x2 per tile) in ONE shared-memory SPD pass. ---
// Mip 3 is 32x16 per tile (4x2 workgroups of 8x8), so each workgroup still belongs to one tile.

@group(0) @binding(0) var<uniform> m4_params: HizParams;
@group(0) @binding(1) var hiz_mip3_src: texture_2d<f32>;
@group(0) @binding(2) var hiz_mip4_out: texture_storage_2d<r32float, write>;
@group(0) @binding(3) var hiz_mip5_out: texture_storage_2d<r32float, write>;
@group(0) @binding(4) var hiz_mip6_out: texture_storage_2d<r32float, write>;

var<workgroup> spd_4_6: array<f32, 64>;

@compute @workgroup_size(8, 8, 1)
fn hiz_build_mips_4_6(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(workgroup_id) wid: vec3<u32>,
) {
    let col = wid.x / (HIZ_TILE_W / 64u);
    let row = wid.y / (HIZ_TILE_H / 64u);
    let slot = row * ATLAS_COLS + col;
    if (((m4_params.effective_mask >> slot) & 1u) == 0u) {
        return;
    }
    let d3 = textureLoad(hiz_mip3_src, vec2<i32>(i32(gid.x), i32(gid.y)), 0).x;
    spd_4_6[lid.y * 8u + lid.x] = d3;
    workgroupBarrier();

    // Mip 4 (4x4 per workgroup)
    if (lid.x < 4u && lid.y < 4u) {
        let sx = lid.x * 2u;
        let sy = lid.y * 2u;
        let d = min(
            min(spd_4_6[sy * 8u + sx], spd_4_6[sy * 8u + sx + 1u]),
            min(spd_4_6[(sy + 1u) * 8u + sx], spd_4_6[(sy + 1u) * 8u + sx + 1u]),
        );
        textureStore(
            hiz_mip4_out,
            vec2<i32>(i32(wid.x * 4u + lid.x), i32(wid.y * 4u + lid.y)),
            vec4<f32>(d, 0.0, 0.0, 0.0),
        );
        spd_4_6[lid.y * 4u + lid.x] = d;
    }
    workgroupBarrier();

    // Mip 5 (2x2 per workgroup)
    if (lid.x < 2u && lid.y < 2u) {
        let sx = lid.x * 2u;
        let sy = lid.y * 2u;
        let d = min(
            min(spd_4_6[sy * 4u + sx], spd_4_6[sy * 4u + sx + 1u]),
            min(spd_4_6[(sy + 1u) * 4u + sx], spd_4_6[(sy + 1u) * 4u + sx + 1u]),
        );
        textureStore(
            hiz_mip5_out,
            vec2<i32>(i32(wid.x * 2u + lid.x), i32(wid.y * 2u + lid.y)),
            vec4<f32>(d, 0.0, 0.0, 0.0),
        );
        spd_4_6[lid.y * 2u + lid.x] = d;
    }
    workgroupBarrier();

    // Mip 6 (1x1 per workgroup)
    if (lid.x == 0u && lid.y == 0u) {
        let d = min(min(spd_4_6[0], spd_4_6[1]), min(spd_4_6[2], spd_4_6[3]));
        textureStore(hiz_mip6_out, vec2<i32>(i32(wid.x), i32(wid.y)), vec4<f32>(d, 0.0, 0.0, 0.0));
    }
}
#endif

#ifdef HIZ_PASS2
// --- Pass 2: test every PVS+frustum candidate against Pass-1 Hi-Z, update persistent vis, compact disoccluded draws. ---

@group(0) @binding(0) var<uniform> p2_params: HizParams;
@group(0) @binding(1) var<storage, read> p2_candidates: array<ClusterCandidate>;
@group(0) @binding(2) var hiz_pyramid: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> p2_vis: array<u32>;
@group(0) @binding(4) var<storage, read> p2_batch_bases: array<u32>;
@group(0) @binding(5) var<storage, read_write> p2_counts: array<atomic<u32>>;
@group(0) @binding(6) var<storage, read_write> p2_indirect: array<DrawIndexedIndirect>;

@compute @workgroup_size(64)
fn hiz_cull_pass2(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= p2_params.candidate_count) {
        return;
    }
    let c = p2_candidates[i];
    let vis_idx = c.slot_id * p2_params.num_clusters + c.cluster_id;
    let reset = ((p2_params.reset_mask >> c.slot_id) & 1u) != 0u;
    let was_vis = select(p2_vis[vis_idx], 1u, reset);
    let clip_from_world = p2_params.slot_clip[c.slot_id];

    // Incremental 8-corner clip-space projection (1 matmul + 7 vec4 adds instead of 8 matmuls).
    let dx = clip_from_world[0] * (c.max_pos.x - c.min_pos.x);
    let dy = clip_from_world[1] * (c.max_pos.y - c.min_pos.y);
    let dz = clip_from_world[2] * (c.max_pos.z - c.min_pos.z);
    let c000 = clip_from_world * vec4<f32>(c.min_pos, 1.0);
    let c100 = c000 + dx;
    let c010 = c000 + dy;
    let c110 = c100 + dy;
    let c001 = c000 + dz;
    let c101 = c100 + dz;
    let c011 = c010 + dz;
    let c111 = c110 + dz;

    let min_w = min(
        min(min(c000.w, c100.w), min(c010.w, c110.w)),
        min(min(c001.w, c101.w), min(c011.w, c111.w)),
    );

    var now_vis = 1u;
    if (min_w > 0.05) {
        let p000 = c000.xyz / c000.w;
        let p100 = c100.xyz / c100.w;
        let p010 = c010.xyz / c010.w;
        let p110 = c110.xyz / c110.w;
        let p001 = c001.xyz / c001.w;
        let p101 = c101.xyz / c101.w;
        let p011 = c011.xyz / c011.w;
        let p111 = c111.xyz / c111.w;

        let pmin = min(min(min(p000, p100), min(p010, p110)), min(min(p001, p101), min(p011, p111)));
        let pmax = max(max(max(p000, p100), max(p010, p110)), max(max(p001, p101), max(p011, p111)));

        let max_z = pmax.z;
        if (max_z < 1.0) {
            let min_u = pmin.x * 0.5 + 0.5;
            let max_u = pmax.x * 0.5 + 0.5;
            let min_v = 0.5 - pmax.y * 0.5;
            let max_v = 0.5 - pmin.y * 0.5;

            if (max_u < 0.0 || min_u > 1.0 || max_v < 0.0 || min_v > 1.0) {
                now_vis = 0u;
            } else {
                let cu0 = clamp(min_u, 0.0, 1.0);
                let cu1 = clamp(max_u, 0.0, 1.0);
                let cv0 = clamp(min_v, 0.0, 1.0);
                let cv1 = clamp(max_v, 0.0, 1.0);

                // Reject clusters whose entire projected screen footprint is strictly sub-pixel (< 1.25 px).
                let px_w = (cu1 - cu0) * f32(p2_params.tile_w);
                let px_h = (cv1 - cv0) * f32(p2_params.tile_h);
                if (max(px_w, px_h) < 1.25) {
                    now_vis = 0u;
                } else {
                let x0 = min(u32(floor(cu0 * f32(HIZ_TILE_W))), HIZ_TILE_W - 1u);
                let x1 = min(u32(floor(cu1 * f32(HIZ_TILE_W))), HIZ_TILE_W - 1u);
                let y0 = min(u32(floor(cv0 * f32(HIZ_TILE_H))), HIZ_TILE_H - 1u);
                let y1 = min(u32(floor(cv1 * f32(HIZ_TILE_H))), HIZ_TILE_H - 1u);

                // O(1) mip selection so footprint covers at most 2x2 texels at chosen mip.
                let span = max(x1 - x0, y1 - y0);
                var mip: u32 = min(select(0u, firstLeadingBit(span), span > 1u), HIZ_MAX_MIP);
                var mx0 = x0 >> mip;
                var mx1 = x1 >> mip;
                var my0 = y0 >> mip;
                var my1 = y1 >> mip;
                if (((mx1 - mx0) > 1u || (my1 - my0) > 1u) && mip < HIZ_MAX_MIP) {
                    mip = mip + 1u;
                    mx0 = mx0 >> 1u;
                    mx1 = mx1 >> 1u;
                    my0 = my0 >> 1u;
                    my1 = my1 >> 1u;
                }

                let col = c.slot_id % ATLAS_COLS;
                let row = c.slot_id / ATLAS_COLS;
                let mip_tw = HIZ_TILE_W >> mip;
                let mip_th = HIZ_TILE_H >> mip;
                let ox = col * mip_tw;
                let oy = row * mip_th;

                var hiz_min = 1.0;
                for (var y = my0; y <= my1; y = y + 1u) {
                    for (var x = mx0; x <= mx1; x = x + 1u) {
                        let d = textureLoad(hiz_pyramid, vec2<i32>(i32(ox + x), i32(oy + y)), i32(mip)).x;
                        hiz_min = min(hiz_min, d);
                    }
                }
                if (max_z < hiz_min - 1e-5) {
                    now_vis = 0u;
                }
                }
            }
        }
    }

    p2_vis[vis_idx] = now_vis;
    if (now_vis == 1u && was_vis == 0u) {
        let dst = p2_batch_bases[c.batch_id] + atomicAdd(&p2_counts[c.batch_id], 1u);
        p2_indirect[dst] = DrawIndexedIndirect(c.index_count, 1u, c.first_index, c.base_vertex, 0u);
    }
}
#endif
