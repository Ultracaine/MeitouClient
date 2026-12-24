//! Native accelerator for MeitouClient.
//!
//! Pure, deterministic kernels whose managed counterparts are transcribed
//! operation-for-operation (integer arithmetic for DDS, IEEE float
//! operations in the same order for the foliage cull). Every entry point
//! returns 1 on success and 0 when the caller must fall back to the
//! managed implementation (unsupported format, bad lengths, null pointers).
//! No allocation, no threads, no I/O: the caller passes contiguous buffers
//! and the kernel writes into them. The C# side probes the library once
//! and falls back permanently if it is absent, so a missing DLL never
//! changes behaviour.

// ---------------------------------------------------------------------------
// Version probe
// ---------------------------------------------------------------------------

/// ABI version. 1: DDS BC1/BC2/BC3/BC4/BC5/RxGB/uncompressed decode,
/// frustum sphere batch, foliage group cull.
#[no_mangle]
pub extern "C" fn meitou_perf_version() -> u32 {
    1
}

// ---------------------------------------------------------------------------
// DDS decode (mirrors DdsDecoder: DecodeBlock / DecodeColourBlock /
// DecodeChannelBlock / DecodeUncompressed, integer arithmetic only)
// ---------------------------------------------------------------------------

// DdsFormat declaration order in DdsFile.cs: Bc1, Bc2, Bc3, Bc4, Bc5, Bc7, Rxgb, Uncompressed.
const BC1: i32 = 0;
const BC2: i32 = 1;
const BC3: i32 = 2;
const BC4: i32 = 3;
const BC5: i32 = 4;
const RXGB: i32 = 6;
const UNCOMPRESSED: i32 = 7;

fn expand565(c: u16, rgba: &mut [i32]) {
    let r = (c >> 11) as i32;
    let g = ((c >> 5) & 0x3f) as i32;
    let b = (c & 0x1f) as i32;
    rgba[0] = (r << 3) | (r >> 2);
    rgba[1] = (g << 2) | (g >> 4);
    rgba[2] = (b << 3) | (b >> 2);
    rgba[3] = 255;
}

#[cfg(target_arch = "x86_64")]
mod simd {
    use std::arch::x86_64::*;

    /// Colour-block palette gather (AVX2): the 16 pixels are the four
    /// packed RGBA palette entries selected by the 2-bit indices. Integer
    /// only, so the result is bit-identical to the scalar loop.
    #[target_feature(enable = "avx2")]
    pub unsafe fn colour_block_gather(palette: &[u32; 4], indices: u32, block: &mut [u8; 64]) {
        let base = palette.as_ptr() as *const i32;
        let out = block.as_mut_ptr() as *mut u32;
        for half in 0..2 {
            let idx: __m256i = _mm256_set_epi32(
                ((indices >> (2 * (half * 8 + 7))) & 3) as i32,
                ((indices >> (2 * (half * 8 + 6))) & 3) as i32,
                ((indices >> (2 * (half * 8 + 5))) & 3) as i32,
                ((indices >> (2 * (half * 8 + 4))) & 3) as i32,
                ((indices >> (2 * (half * 8 + 3))) & 3) as i32,
                ((indices >> (2 * (half * 8 + 2))) & 3) as i32,
                ((indices >> (2 * (half * 8 + 1))) & 3) as i32,
                ((indices >> (2 * (half * 8))) & 3) as i32,
            );
            let gathered = _mm256_i32gather_epi32(base, idx, 4);
            _mm256_storeu_si256(out.add(half * 8) as *mut __m256i, gathered);
        }
    }

    /// Channel-block palette shuffle (SSE3): 16 values selected by 3-bit
    /// indices from an 8-entry palette. Integer only, bit-identical.
    #[target_feature(enable = "sse3")]
    pub unsafe fn channel_block_shuffle(palette: &[u8; 16], bits: u64, values: &mut [u8; 16]) {
        let table = _mm_loadu_si128(palette.as_ptr() as *const __m128i);
        for half in 0..2 {
            let mut mask = [0u8; 16];
            for j in 0..8 {
                mask[j] = ((bits >> (3 * (half * 8 + j))) & 7) as u8;
            }
            let shuffled = _mm_shuffle_epi8(table, _mm_loadu_si128(mask.as_ptr() as *const __m128i));
            _mm_storeu_si128(values.as_mut_ptr().add(half * 8) as *mut __m128i, shuffled);
        }
    }

    /// Frustum test for 4 spheres at once (SSE2). Per lane the dot is
    /// accumulated in the same order as the scalar loop
    /// (`p.x*s.x + p.y*s.y + p.z*s.z + p.w`), and the threshold is
    /// `radius * (-length)`, so every comparison is bit-identical.
    #[target_feature(enable = "sse2")]
    pub unsafe fn spheres_visible_4(
        spheres: &[f32; 16],
        planes: &[f32],
        lengths: &[f32],
        out: &mut [u8; 4],
    ) {
        let x = _mm_set_ps(spheres[12], spheres[8], spheres[4], spheres[0]);
        let y = _mm_set_ps(spheres[13], spheres[9], spheres[5], spheres[1]);
        let z = _mm_set_ps(spheres[14], spheres[10], spheres[6], spheres[2]);
        let r = _mm_set_ps(spheres[15], spheres[11], spheres[7], spheres[3]);
        let mut vis = _mm_set1_ps(1.0);
        for (pi, p) in planes.chunks_exact(4).enumerate() {
            let dot = _mm_add_ps(
                _mm_add_ps(
                    _mm_add_ps(
                        _mm_mul_ps(_mm_set1_ps(p[0]), x),
                        _mm_mul_ps(_mm_set1_ps(p[1]), y),
                    ),
                    _mm_mul_ps(_mm_set1_ps(p[2]), z),
                ),
                _mm_set1_ps(p[3]),
            );
            let threshold = _mm_mul_ps(r, _mm_set1_ps(-lengths[pi]));
            vis = _mm_and_ps(vis, _mm_cmpge_ps(dot, threshold));
        }
        // movemask reads the sign bit, so test "vis != 0" (cmpne yields -1.0).
        let mask = _mm_movemask_ps(_mm_cmpneq_ps(vis, _mm_setzero_ps()));
        for i in 0..4 {
            out[i] = if (mask >> i) & 1 != 0 { 1 } else { 0 };
        }
    }
}

fn decode_colour_block(src: &[u8], block: &mut [u8; 64], allow_one_bit_alpha: bool) {
    let c0 = u16::from_le_bytes([src[0], src[1]]);
    let c1 = u16::from_le_bytes([src[2], src[3]]);
    let indices = u32::from_le_bytes([src[4], src[5], src[6], src[7]]);
    let mut palette = [0i32; 16];
    expand565(c0, &mut palette[0..4]);
    expand565(c1, &mut palette[4..8]);
    if c0 > c1 || !allow_one_bit_alpha {
        for ch in 0..3 {
            palette[8 + ch] = (2 * palette[ch] + palette[4 + ch] + 1) / 3;
            palette[12 + ch] = (palette[ch] + 2 * palette[4 + ch] + 1) / 3;
        }
    } else {
        for ch in 0..3 {
            palette[8 + ch] = (palette[ch] + palette[4 + ch] + 1) / 2;
            palette[12 + ch] = 0;
        }
        palette[15] = 0;
    }
    palette[11] = 255;
    if c0 > c1 || !allow_one_bit_alpha {
        palette[15] = 255;
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        let packed: [u32; 4] = std::array::from_fn(|k| {
            (palette[k * 4] as u32)
                | ((palette[k * 4 + 1] as u32) << 8)
                | ((palette[k * 4 + 2] as u32) << 16)
                | ((palette[k * 4 + 3] as u32) << 24)
        });
        unsafe { simd::colour_block_gather(&packed, indices, block) };
        return;
    }
    for i in 0..16 {
        let p = ((indices >> (2 * i)) & 3) as usize * 4;
        for ch in 0..4 {
            block[i * 4 + ch] = palette[p + ch] as u8;
        }
    }
}

fn decode_channel_block(src: &[u8], values: &mut [u8; 16]) {
    let a0 = src[0] as i32;
    let a1 = src[1] as i32;
    let mut palette = [0i32; 8];
    palette[0] = a0;
    palette[1] = a1;
    if a0 > a1 {
        for i in 1..=6i32 {
            palette[(i + 1) as usize] = ((7 - i) * a0 + i * a1 + 3) / 7;
        }
    } else {
        for i in 1..=4i32 {
            palette[(i + 1) as usize] = ((5 - i) * a0 + i * a1 + 2) / 5;
        }
        palette[6] = 0;
        palette[7] = 255;
    }
    let mut bits: u64 = 0;
    for i in 0..6 {
        bits |= (src[2 + i] as u64) << (8 * i);
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("sse3") {
        let mut table = [0u8; 16];
        for i in 0..8 {
            table[i] = palette[i] as u8;
        }
        unsafe { simd::channel_block_shuffle(&table, bits, values) };
        return;
    }
    for i in 0..16 {
        values[i] = palette[((bits >> (3 * i)) & 7) as usize] as u8;
    }
}

fn decode_block(format: i32, src: &[u8], block: &mut [u8; 64], channel: &mut [u8; 16]) -> bool {
    match format {
        BC1 => decode_colour_block(src, block, true),
        BC2 => {
            decode_colour_block(&src[8..], block, false);
            for i in 0..16 {
                let a4 = ((src[i / 2] >> ((i % 2) * 4)) & 0xF) as u8;
                block[i * 4 + 3] = a4 * 17;
            }
        }
        BC3 => {
            decode_colour_block(&src[8..], block, false);
            decode_channel_block(src, channel);
            for i in 0..16 {
                block[i * 4 + 3] = channel[i];
            }
        }
        RXGB => {
            decode_colour_block(&src[8..], block, false);
            decode_channel_block(src, channel);
            for i in 0..16 {
                block[i * 4] = channel[i];
                block[i * 4 + 3] = 255;
            }
        }
        BC4 => {
            decode_channel_block(src, channel);
            for i in 0..16 {
                block[i * 4] = channel[i];
                block[i * 4 + 1] = channel[i];
                block[i * 4 + 2] = channel[i];
                block[i * 4 + 3] = 255;
            }
        }
        BC5 => {
            decode_channel_block(src, channel);
            for i in 0..16 {
                block[i * 4] = channel[i];
            }
            decode_channel_block(&src[8..], channel);
            for i in 0..16 {
                block[i * 4 + 1] = channel[i];
                block[i * 4 + 2] = 0;
                block[i * 4 + 3] = 255;
            }
        }
        _ => return false,
    }
    true
}

fn copy_block(block: &[u8; 64], rgba: &mut [u8], bx: usize, by: usize, width: usize, height: usize) {
    for y in 0..4 {
        let py = by * 4 + y;
        if py >= height {
            break;
        }
        let columns = std::cmp::min(4, width - bx * 4);
        let src = &block[y * 16..y * 16 + columns * 4];
        let dst = &mut rgba[(py * width + bx * 4) * 4..(py * width + bx * 4) * 4 + columns * 4];
        dst.copy_from_slice(src);
    }
}

struct Channel {
    mask: u32,
    shift: u32,
    max: u32,
}

fn channel_of(mask: u32) -> Channel {
    if mask == 0 {
        return Channel { mask: 0, shift: 0, max: 0 };
    }
    let shift = mask.trailing_zeros();
    Channel { mask, shift, max: mask >> shift }
}

fn extract(c: &Channel, value: u32, absent: u8) -> u8 {
    if c.mask == 0 {
        absent
    } else {
        ((((value & c.mask) >> c.shift) * 255 + c.max / 2) / c.max) as u8
    }
}

fn decode_uncompressed(
    bit_count: i32,
    red: u32,
    green: u32,
    blue: u32,
    alpha: u32,
    luminance: bool,
    data: &[u8],
    width: usize,
    height: usize,
    rgba: &mut [u8],
) -> bool {
    let bpp = (bit_count / 8) as usize;
    if bpp == 0 || data.len() < width * height * bpp {
        return false;
    }
    let r = channel_of(red);
    let g = channel_of(green);
    let b = channel_of(blue);
    let a = channel_of(alpha);
    for i in 0..width * height {
        let mut v: u32 = 0;
        for k in 0..bpp {
            v |= (data[i * bpp + k] as u32) << (8 * k);
        }
        let r8 = extract(&r, v, 0);
        rgba[i * 4] = r8;
        rgba[i * 4 + 1] = if luminance { r8 } else { extract(&g, v, 0) };
        rgba[i * 4 + 2] = if luminance { r8 } else { extract(&b, v, 0) };
        rgba[i * 4 + 3] = extract(&a, v, 255);
    }
    true
}

/// Decodes one surface (one depth slice). Returns 1 on success, 0 on
/// fallback (BC7, unsupported format, bad lengths, null pointers).
#[no_mangle]
pub extern "C" fn meitou_dds_decode(
    format: i32,
    bit_count: i32,
    red: u32,
    green: u32,
    blue: u32,
    alpha: u32,
    luminance: u8,
    data: *const u8,
    data_len: usize,
    width: usize,
    height: usize,
    out: *mut u8,
    out_len: usize,
) -> i32 {
    if data.is_null() || out.is_null() || width == 0 || height == 0 || out_len < width * height * 4 {
        return 0;
    }
    let data_slice = unsafe { std::slice::from_raw_parts(data, data_len) };
    let out_slice = unsafe { std::slice::from_raw_parts_mut(out, out_len) };
    if format == UNCOMPRESSED {
        return if decode_uncompressed(
            bit_count, red, green, blue, alpha, luminance != 0, data_slice, width, height, out_slice,
        ) {
            1
        } else {
            0
        };
    }
    let block_bytes: usize = match format {
        BC1 | BC4 => 8,
        BC2 | BC3 | BC5 | RXGB => 16,
        _ => return 0,
    };
    let blocks_x = (width + 3) / 4;
    let blocks_y = (height + 3) / 4;
    if data_slice.len() < blocks_x * blocks_y * block_bytes {
        return 0;
    }
    let mut block = [0u8; 64];
    let mut channel = [0u8; 16];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let src = &data_slice[(by * blocks_x + bx) * block_bytes..(by * blocks_x + bx + 1) * block_bytes];
            if !decode_block(format, src, &mut block, &mut channel) {
                return 0;
            }
            copy_block(&block, out_slice, bx, by, width, height);
        }
    }
    1
}

// ---------------------------------------------------------------------------
// Frustum sphere batch (mirrors FrustumTests.SphereVisible, normal lengths
// computed once per call instead of once per sphere per plane)
// ---------------------------------------------------------------------------

/// planes: count x 4 floats (xyz normal, w offset).
/// spheres: count x 4 floats (centre xyz, radius w). out: count bytes.
/// Returns 1 on success, 0 on null pointers.
#[no_mangle]
pub extern "C" fn meitou_sphere_visible_batch(
    planes: *const f32,
    plane_count: usize,
    spheres: *const f32,
    sphere_count: usize,
    out: *mut u8,
) -> i32 {
    if planes.is_null() || spheres.is_null() || out.is_null() {
        return 0;
    }
    let planes_slice = unsafe { std::slice::from_raw_parts(planes, plane_count * 4) };
    let spheres_slice = unsafe { std::slice::from_raw_parts(spheres, sphere_count * 4) };
    let out_slice = unsafe { std::slice::from_raw_parts_mut(out, sphere_count) };
    let mut lengths = Vec::with_capacity(plane_count);
    for p in planes_slice.chunks_exact(4) {
        lengths.push((p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt());
    }
    let mut idx = 0;
    #[cfg(target_arch = "x86_64")]
    {
        for chunk in 0..(sphere_count / 4) {
            let mut group = [0f32; 16];
            group.copy_from_slice(&spheres_slice[chunk * 16..(chunk + 1) * 16]);
            let mut out4 = [0u8; 4];
            unsafe { simd::spheres_visible_4(&group, planes_slice, &lengths, &mut out4) };
            out_slice[idx..idx + 4].copy_from_slice(&out4);
            idx += 4;
        }
    }
    for s in spheres_slice[idx * 4..].chunks_exact(4) {
        let mut visible = true;
        for (pi, p) in planes_slice.chunks_exact(4).enumerate() {
            if p[0] * s[0] + p[1] * s[1] + p[2] * s[2] + p[3] < -s[3] * lengths[pi] {
                visible = false;
                break;
            }
        }
        out_slice[idx] = if visible { 1 } else { 0 };
        idx += 1;
    }
    1
}

// ---------------------------------------------------------------------------
// Foliage group cull (mirrors FoliageCull.CullGroup, including Pack /
// PackMesh / PackImpostor, the range fade, the precomputed-length sphere
// test, NearMarked and the FogVolumes.WriteCull fog test)
// ---------------------------------------------------------------------------

/// One FoliageInstanceRecord: transform (16 floats, M11..M44),
/// sphere (4), ground (4) — 96 bytes, sequential.
#[repr(C)]
pub struct InstanceRecord {
    pub transform: [f32; 16],
    pub sphere: [f32; 4],
    pub ground: [f32; 4],
}

const HIDDEN: f32 = -2.0;
const MARK: f32 = 1.25;

fn clamp01(v: f32) -> f32 {
    if v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

fn pack(w: f32) -> f32 {
    if w >= 0.999 {
        2.0
    } else {
        w
    }
}

fn pack_mesh(m: f32, w: f32) -> f32 {
    if m > 0.0 {
        if m < 1.0 {
            m
        } else {
            pack(w)
        }
    } else {
        HIDDEN
    }
}

fn pack_impostor(m: f32, w: f32) -> f32 {
    if m < 1.0 {
        if m > 0.0 {
            -m
        } else {
            pack(w)
        }
    } else {
        HIDDEN
    }
}

fn near_marked(packed: f32, sphere: &[f32; 4], eye: (f32, f32), near: [f32; 4]) -> f32 {
    if near[1] <= 0.0 || packed < 1.0 || sphere[3] < near[2] {
        return packed;
    }
    let dx = sphere[0] - eye.0;
    let dy = sphere[1] - near[0];
    let dz = sphere[2] - eye.1;
    let distance = (dx * dx + dy * dy + dz * dz).sqrt();
    if distance - sphere[3] < near[1] {
        MARK
    } else {
        packed
    }
}

/// Fog test from a FogVolumes.WriteCull array of 10 Vector4.
/// [0]: box min, w = atmosphere radius squared.
/// [1]: box max, w = 1 when an occluder block exists.
/// [2]: eye, w = hide radius squared. [3..9]: block planes.
fn fog_covers(fog: &[f32], min: [f32; 3], max: [f32; 3]) -> bool {
    let eye = [fog[8], fog[9], fog[10]];
    let nearest = [
        eye[0].clamp(min[0], max[0]),
        eye[1].clamp(min[1], max[1]),
        eye[2].clamp(min[2], max[2]),
    ];
    let d0 = nearest[0] - eye[0];
    let d1 = nearest[1] - eye[1];
    let d2 = nearest[2] - eye[2];
    let dist_sq = d0 * d0 + d1 * d1 + d2 * d2;
    if fog[3] > 0.0 && dist_sq >= fog[3] {
        return true;
    }
    if fog[7] != 1.0 {
        return false;
    }
    if dist_sq < fog[11] {
        return false;
    }
    if min[0] < fog[0] || min[1] < fog[1] || min[2] < fog[2]
        || max[0] > fog[4] || max[1] > fog[5] || max[2] > fog[6]
    {
        return false;
    }
    for k in 0..7 {
        let p = &fog[(3 + k) * 4..(3 + k) * 4 + 4];
        let top = (if p[0] >= 0.0 { p[0] * max[0] } else { p[0] * min[0] })
            + (if p[1] >= 0.0 { p[1] * max[1] } else { p[1] * min[1] })
            + (if p[2] >= 0.0 { p[2] * max[2] } else { p[2] * min[2] });
        if top >= p[3] - 1.0 {
            return false;
        }
    }
    true
}

/// Culls one group. Output spans must each have capacity >= instance_count
/// (the caller sizes them). counts_out: [visible, impostor, in_range, fog_culled].
/// fog: 10 Vector4, valid only when fog_enabled != 0.
/// Returns 1 on success, 0 on fallback (null pointers, bad capacities).
#[no_mangle]
pub extern "C" fn meitou_foliage_cull_group(
    instances: *const InstanceRecord,
    instance_count: usize,
    planes: *const f32,
    plane_count: usize,
    range: f32,
    range_squared: f32,
    inverse_band: f32,
    transition: f32,
    inverse_transition_band: f32,
    gain: f32,
    eye_x: f32,
    eye_z: f32,
    parts: i32,
    record: u8,
    visible_out: *mut f32,
    visible_cap: usize,
    impostor_out: *mut f32,
    impostor_cap: usize,
    in_range_out: *mut i32,
    in_range_cap: usize,
    in_range_fade_out: *mut f32,
    in_range_mesh_out: *mut f32,
    in_range_impostor_out: *mut f32,
    fog: *const f32,
    fog_enabled: u8,
    near: *const f32,
    counts_out: *mut i32,
) -> i32 {
    if instances.is_null() || planes.is_null() || visible_out.is_null() || impostor_out.is_null()
        || in_range_out.is_null() || in_range_fade_out.is_null() || in_range_mesh_out.is_null()
        || in_range_impostor_out.is_null() || near.is_null() || counts_out.is_null()
        || visible_cap < instance_count || impostor_cap < instance_count || in_range_cap < instance_count
    {
        return 0;
    }
    if fog_enabled != 0 && fog.is_null() {
        return 0;
    }
    let instances_slice = unsafe { std::slice::from_raw_parts(instances, instance_count) };
    let planes_slice = unsafe { std::slice::from_raw_parts(planes, plane_count * 4) };
    let visible = unsafe { std::slice::from_raw_parts_mut(visible_out, visible_cap * 16) };
    let impostor = unsafe { std::slice::from_raw_parts_mut(impostor_out, impostor_cap * 16) };
    let in_range = unsafe { std::slice::from_raw_parts_mut(in_range_out, in_range_cap) };
    let in_range_fade = unsafe { std::slice::from_raw_parts_mut(in_range_fade_out, in_range_cap) };
    let in_range_mesh = unsafe { std::slice::from_raw_parts_mut(in_range_mesh_out, in_range_cap) };
    let in_range_impostor = unsafe { std::slice::from_raw_parts_mut(in_range_impostor_out, in_range_cap) };
    let near_slice = unsafe { std::slice::from_raw_parts(near, 4) };
    let near = [near_slice[0], near_slice[1], near_slice[2], near_slice[3]];
    let fog_slice: &[f32] = if fog_enabled != 0 {
        unsafe { std::slice::from_raw_parts(fog, 40) }
    } else {
        &[]
    };
    let counts = unsafe { std::slice::from_raw_parts_mut(counts_out, 4) };

    let mut lengths = Vec::with_capacity(plane_count);
    for p in planes_slice.chunks_exact(4) {
        lengths.push((p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt());
    }

    let mut visible_count = 0usize;
    let mut impostor_count = 0usize;
    let mut in_range_count = 0usize;
    let mut fog_culled = 0usize;
    let split = transition < f32::INFINITY;

    for (i, r) in instances_slice.iter().enumerate() {
        let dx = r.ground[0] - eye_x;
        let dz = r.ground[1] - eye_z;
        let d2 = dx * dx + dz * dz;
        if d2 >= range_squared {
            continue;
        }
        let d = d2.sqrt();
        let w = clamp01((range - d) * inverse_band) * gain;
        let mut mesh = pack(w);
        let mut impostor_val = HIDDEN;
        if split {
            let m = clamp01((transition - d) * inverse_transition_band);
            mesh = if parts & 1 != 0 { pack_mesh(m, w) } else { HIDDEN };
            impostor_val = if parts & 2 != 0 { pack_impostor(m, w) } else { HIDDEN };
        }
        if record != 0 {
            in_range[in_range_count] = i as i32;
            in_range_mesh[in_range_count] = mesh;
            in_range_impostor[in_range_count] = impostor_val;
            in_range_fade[in_range_count] = w;
            in_range_count += 1;
        }
        let mut visible_sphere = true;
        for (pi, p) in planes_slice.chunks_exact(4).enumerate() {
            if p[0] * r.sphere[0] + p[1] * r.sphere[1] + p[2] * r.sphere[2] + p[3]
                < -r.sphere[3] * lengths[pi]
            {
                visible_sphere = false;
                break;
            }
        }
        if !visible_sphere {
            continue;
        }
        if fog_enabled != 0 && (mesh > HIDDEN || impostor_val > HIDDEN) {
            let min = [r.sphere[0] - r.sphere[3], r.sphere[1] - r.sphere[3], r.sphere[2] - r.sphere[3]];
            let max = [r.sphere[0] + r.sphere[3], r.sphere[1] + r.sphere[3], r.sphere[2] + r.sphere[3]];
            if fog_covers(fog_slice, min, max) {
                fog_culled += 1;
                continue;
            }
        }
        if mesh > HIDDEN {
            let base = visible_count * 16;
            visible[base..base + 16].copy_from_slice(&r.transform);
            visible[base + 3] = near_marked(mesh, &r.sphere, (eye_x, eye_z), near);
            visible_count += 1;
        }
        if impostor_val > HIDDEN {
            let base = impostor_count * 16;
            impostor[base..base + 16].copy_from_slice(&r.transform);
            impostor[base + 3] = impostor_val;
            impostor_count += 1;
        }
    }
    counts[0] = visible_count as i32;
    counts[1] = impostor_count as i32;
    counts[2] = in_range_count as i32;
    counts[3] = fog_culled as i32;
    1
}

// ---------------------------------------------------------------------------
// Bilinear height batch over a row-major grid (the GroundHeights /
// HeightWindow interpolation, float arithmetic in the same order)
// ---------------------------------------------------------------------------

/// samples: width*height floats, row-major. queries: count x 2 (u, v in
/// grid coordinates). out: count floats. Clamps u/v to the grid, exactly
/// like the managed window interpolation with its edge clamping.
/// Returns 1 on success, 0 on null pointers or bad sizes.
#[no_mangle]
pub extern "C" fn meitou_bilinear_f32_batch(
    samples: *const f32,
    width: usize,
    height: usize,
    queries: *const f32,
    count: usize,
    out: *mut f32,
) -> i32 {
    if samples.is_null() || queries.is_null() || out.is_null() || width < 2 || height < 2 {
        return 0;
    }
    let samples_slice = unsafe { std::slice::from_raw_parts(samples, width * height) };
    let queries_slice = unsafe { std::slice::from_raw_parts(queries, count * 2) };
    let out_slice = unsafe { std::slice::from_raw_parts_mut(out, count) };
    for (idx, q) in queries_slice.chunks_exact(2).enumerate() {
        let u = q[0].clamp(0.0, (width - 1) as f32);
        let v = q[1].clamp(0.0, (height - 1) as f32);
        let i = ((u as usize).min(width - 2)) as usize;
        let j = ((v as usize).min(height - 2)) as usize;
        let fu = u - i as f32;
        let fv = v - j as f32;
        let h00 = samples_slice[j * width + i];
        let h10 = samples_slice[j * width + i + 1];
        let h01 = samples_slice[(j + 1) * width + i];
        let h11 = samples_slice[(j + 1) * width + i + 1];
        out_slice[idx] = h00 * (1.0 - fu) * (1.0 - fv) + h10 * fu * (1.0 - fv)
            + h01 * (1.0 - fu) * fv + h11 * fu * fv;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bc1_opaque_and_one_bit_alpha() {
        // c0 = c1 = white (0xFFFF), indices all 0 -> every pixel white.
        let src = [0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0];
        let mut block = [0u8; 64];
        let mut channel = [0u8; 16];
        assert!(decode_block(BC1, &src, &mut block, &mut channel));
        for i in 0..16 {
            assert_eq!(&block[i * 4..i * 4 + 4], &[255, 255, 255, 255]);
        }
    }

    #[test]
    fn bc1_three_colours_when_c0_le_c1() {
        // c0 = black, c1 = white, index 2 -> midpoint (128,128,128,255),
        // index 3 -> transparent black.
        let src = [0x00, 0x00, 0xFF, 0xFF, 0b10, 0, 0, 0];
        let mut block = [0u8; 64];
        let mut channel = [0u8; 16];
        assert!(decode_block(BC1, &src, &mut block, &mut channel));
        assert_eq!(&block[0..4], &[128, 128, 128, 255]); // index 2
        let src2 = [0x00, 0x00, 0xFF, 0xFF, 0b11, 0, 0, 0];
        assert!(decode_block(BC1, &src2, &mut block, &mut channel));
        assert_eq!(&block[0..4], &[0, 0, 0, 0]); // index 3, transparent
    }

    #[test]
    fn bc3_alpha_interpolation() {
        // a0 = 0, a1 = 255 (a0 <= a1: 6 steps + 0/255), first index 0 -> 0.
        let src = [0, 255, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0];
        let mut block = [0u8; 64];
        let mut channel = [0u8; 16];
        assert!(decode_block(BC3, &src, &mut block, &mut channel));
        assert_eq!(block[3], 0);
        assert_eq!(block[0], 255); // colour index 0 -> white
    }

    #[test]
    fn bc4_replicates_channel() {
        let src = [0, 255, 0, 0, 0, 0, 0, 0];
        let mut block = [0u8; 64];
        let mut channel = [0u8; 16];
        assert!(decode_block(BC4, &src, &mut block, &mut channel));
        assert_eq!(&block[0..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn bc5_two_channels() {
        let src = [0, 255, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0];
        let mut block = [0u8; 64];
        let mut channel = [0u8; 16];
        assert!(decode_block(BC5, &src, &mut block, &mut channel));
        assert_eq!(&block[0..4], &[0, 255, 0, 255]);
    }

    #[test]
    fn uncompressed_masks() {
        // RGBA8: value 0xFF804020 -> red 0x20=32, green 0x40=64, blue 0x80=128, alpha 255.
        let data = [0x20, 0x40, 0x80, 0xFF];
        let mut out = [0u8; 4];
        assert!(decode_uncompressed(
            32, 0x0000FF, 0x00FF00, 0xFF0000, 0xFF000000, false, &data, 1, 1, &mut out,
        ));
        assert_eq!(out, [32, 64, 128, 255]);
    }

    #[test]
    fn frustum_batch() {
        // One plane x + 0 >= 0 (normal (1,0,0), w 0): sphere at x=-1 r=0.5 out,
        // sphere at x=1 r=0.5 in.
        let planes = [1.0f32, 0.0, 0.0, 0.0];
        let spheres = [-1.0f32, 0.0, 0.0, 0.5, 1.0, 0.0, 0.0, 0.5];
        let mut out = [0u8; 2];
        assert_eq!(meitou_sphere_visible_batch(
            planes.as_ptr(), 1, spheres.as_ptr(), 2, out.as_mut_ptr(),
        ), 1);
        assert_eq!(out, [0, 1]);
    }

    #[test]
    fn frustum_batch_simd_and_remainder() {
        // Plane x + 0 >= 0; five spheres: four through the SIMD chunk, one remainder.
        let planes = [1.0f32, 0.0, 0.0, 0.0];
        let spheres = [
            -1.0f32, 0.0, 0.0, 0.5, // out
            1.0, 0.0, 0.0, 0.5, // in
            0.5, 0.0, 0.0, 0.5, // in (touches plane)
            -0.5, 0.0, 0.0, 0.5, // in (touches the plane: dot == -radius * length)
            2.0, 0.0, 0.0, 1.0, // in (remainder)
        ];
        let mut out = [0u8; 5];
        assert_eq!(meitou_sphere_visible_batch(
            planes.as_ptr(), 1, spheres.as_ptr(), 5, out.as_mut_ptr(),
        ), 1);
        assert_eq!(out, [0, 1, 1, 1, 1]);
    }

    #[test]
    fn pack_rules() {
        assert_eq!(pack(0.999), 2.0);
        assert_eq!(pack(0.5), 0.5);
        assert_eq!(pack_mesh(0.5, 0.25), 0.5);
        assert_eq!(pack_mesh(1.0, 0.25), 0.25);
        assert_eq!(pack_mesh(0.0, 0.25), HIDDEN);
        assert_eq!(pack_impostor(0.5, 0.25), -0.5);
        assert_eq!(pack_impostor(0.0, 0.25), 0.25);
        assert_eq!(pack_impostor(1.0, 0.25), HIDDEN);
    }

    #[test]
    fn bilinear_batch() {
        // 2x2 grid, corners 0, 10, 20, 30.
        let samples = [0.0f32, 10.0, 20.0, 30.0];
        let queries = [0.5f32, 0.5];
        let mut out = [0.0f32; 1];
        assert_eq!(meitou_bilinear_f32_batch(
            samples.as_ptr(), 2, 2, queries.as_ptr(), 1, out.as_mut_ptr(),
        ), 1);
        assert_eq!(out[0], 15.0);
    }
}
