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

/// ABI version. 1: DDS BC1/BC2/BC3/BC4/BC5/BC7/RxGB/uncompressed decode,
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
const BC7: i32 = 5;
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

// ---------------------------------------------------------------------------
// BC7 (BPTC) block decode (mirrors Bc7.DecodeBlock, integer arithmetic only;
// tables are the published partition/anchor tables from Bc7.cs)
// ---------------------------------------------------------------------------

type Bc7Mode = (i32, i32, i32, i32, i32, i32, i32, i32, i32);
// (subsets, part_bits, rot_bits, sel_bits, color_bits, alpha_bits, p_bits, idx_bits, idx2_bits)
const BC7_MODES: [Bc7Mode; 8] = [(3, 4, 0, 0, 4, 0, 1, 3, 0), (2, 6, 0, 0, 6, 0, 2, 3, 0), (3, 6, 0, 0, 5, 0, 0, 2, 0), (2, 6, 0, 0, 7, 0, 1, 2, 0), (1, 0, 2, 1, 5, 6, 0, 2, 3), (1, 0, 2, 0, 7, 8, 0, 2, 2), (1, 0, 0, 0, 7, 7, 1, 4, 0), (2, 6, 0, 0, 5, 5, 1, 2, 0)];
const BC7_WEIGHTS2: [i32; 4] = [0, 21, 43, 64];
const BC7_WEIGHTS3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const BC7_WEIGHTS4: [i32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];
const BC7_SUBSETS2: [u32; 64] = [0x50505050, 0x40404040, 0x54545454, 0x54505040, 0x50404000, 0x55545450, 0x55545040, 0x54504000, 0x50400000, 0x55555450, 0x55544000, 0x54400000, 0x55555440, 0x55550000, 0x55555500, 0x55000000, 0x55150100, 0x00004054, 0x15010000, 0x00405054, 0x00004050, 0x15050100, 0x05010000, 0x40505054, 0x00404050, 0x05010100, 0x14141414, 0x05141450, 0x01155440, 0x00555500, 0x15014054, 0x05414150, 0x44444444, 0x55005500, 0x11441144, 0x05055050, 0x05500550, 0x11114444, 0x41144114, 0x44111144, 0x15055054, 0x01055040, 0x05041050, 0x05455150, 0x14414114, 0x50050550, 0x41411414, 0x00141400, 0x00041504, 0x00105410, 0x10541000, 0x04150400, 0x50410514, 0x41051450, 0x05415014, 0x14054150, 0x41050514, 0x41505014, 0x40011554, 0x54150140, 0x50505500, 0x00555050, 0x15151010, 0x54540404];
const BC7_SUBSETS3: [u32; 64] = [0xAA685050, 0x6A5A5040, 0x5A5A4200, 0x5450A0A8, 0xA5A50000, 0xA0A05050, 0x5555A0A0, 0x5A5A5050, 0xAA550000, 0xAA555500, 0xAAAA5500, 0x90909090, 0x94949494, 0xA4A4A4A4, 0xA9A59450, 0x2A0A4250, 0xA5945040, 0x0A425054, 0xA5A5A500, 0x55A0A0A0, 0xA8A85454, 0x6A6A4040, 0xA4A45000, 0x1A1A0500, 0x0050A4A4, 0xAAA59090, 0x14696914, 0x69691400, 0xA08585A0, 0xAA821414, 0x50A4A450, 0x6A5A0200, 0xA9A58000, 0x5090A0A8, 0xA8A09050, 0x24242424, 0x00AA5500, 0x24924924, 0x24499224, 0x50A50A50, 0x500AA550, 0xAAAA4444, 0x66660000, 0xA5A0A5A0, 0x50A050A0, 0x69286928, 0x44AAAA44, 0x66666600, 0xAA444444, 0x54A854A8, 0x95809580, 0x96969600, 0xA85454A8, 0x80959580, 0xAA141414, 0x96960000, 0xAAAA1414, 0xA05050A0, 0xA0A5A5A0, 0x96000000, 0x40804080, 0xA9A8A9A8, 0xAAAAAA44, 0x2A4A5254];
const BC7_ANCHOR2: [u8; 64] = [15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15];
const BC7_ANCHOR3_A: [u8; 64] = [3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3, 3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6, 8, 5, 15, 15, 8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5, 15, 15, 15, 15, 3, 15, 5, 5, 5, 8, 5, 10, 5, 10, 8, 13, 15, 12, 3, 3];
const BC7_ANCHOR3_B: [u8; 64] = [15, 8, 8, 3, 15, 15, 3, 8, 15, 15, 15, 15, 15, 15, 15, 8, 15, 8, 15, 3, 15, 8, 15, 8, 3, 15, 6, 10, 15, 15, 10, 8, 15, 3, 15, 10, 10, 8, 9, 10, 6, 15, 8, 15, 3, 6, 6, 8, 15, 3, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 3, 15, 15, 8];

struct Bc7Reader {
    lo: u64,
    hi: u64,
    pos: i32,
}

impl Bc7Reader {
    fn read(&mut self, n: i32) -> i32 {
        if n == 0 {
            return 0;
        }
        if self.pos >= 128 {
            self.pos += n;
            return 0;
        }
        let mut v: u64 = if self.pos < 64 { self.lo >> self.pos } else { self.hi >> (self.pos - 64) };
        if self.pos < 64 && self.pos + n > 64 {
            v |= self.hi << (64 - self.pos);
        }
        self.pos += n;
        (v & ((1u64 << n) - 1)) as i32
    }
}

fn bc7_weight(bits: i32, index: i32) -> i32 {
    match bits {
        2 => BC7_WEIGHTS2[index as usize],
        3 => BC7_WEIGHTS3[index as usize],
        _ => BC7_WEIGHTS4[index as usize],
    }
}

fn bc7_mix(a: i32, b: i32, w: i32) -> i32 {
    (a * (64 - w) + b * w + 32) >> 6
}

fn decode_bc7_block(src: &[u8], block: &mut [u8; 64]) -> bool {
    if src.len() < 16 {
        return false;
    }
    let lo = u64::from_le_bytes([src[0], src[1], src[2], src[3], src[4], src[5], src[6], src[7]]);
    let hi = u64::from_le_bytes([src[8], src[9], src[10], src[11], src[12], src[13], src[14], src[15]]);
    let mut reader = Bc7Reader { lo, hi, pos: 0 };
    let mut mode = 0;
    while mode < 8 && reader.read(1) == 0 {
        mode += 1;
    }
    if mode >= 8 {
        for b in block.iter_mut() {
            *b = 0;
        }
        return true;
    }
    let m = BC7_MODES[mode];
    let partition = reader.read(m.1);
    let rotation = reader.read(m.2);
    let selection = reader.read(m.3);
    let endpoints = (m.0 * 2) as usize;
    let mut raw = [0i32; 24];
    for ch in 0..3usize {
        for e in 0..endpoints {
            raw[e * 4 + ch] = reader.read(m.4);
        }
    }
    for e in 0..endpoints {
        raw[e * 4 + 3] = if m.5 > 0 { reader.read(m.5) } else { 0 };
    }
    let mut pbit = [0i32; 6];
    if m.6 == 1 {
        for e in 0..endpoints {
            pbit[e] = reader.read(1);
        }
    } else if m.6 == 2 {
        for s in 0..(m.0 as usize) {
            let v = reader.read(1);
            pbit[s * 2] = v;
            pbit[s * 2 + 1] = v;
        }
    }
    let mut ep = [0i32; 24];
    for e in 0..endpoints {
        for ch in 0..4usize {
            let mut bits = if ch < 3 { m.4 } else { m.5 };
            if bits == 0 {
                ep[e * 4 + ch] = 255;
                continue;
            }
            let mut v = raw[e * 4 + ch];
            if m.6 != 0 {
                v = v << 1 | pbit[e];
                bits += 1;
            }
            ep[e * 4 + ch] = (v << (8 - bits)) | if 2 * bits >= 8 { v >> (2 * bits - 8) } else { v << (8 - (2 * bits)) };
        }
    }
    let subsets: u32 = if m.0 == 1 { 0 } else if m.0 == 2 { BC7_SUBSETS2[partition as usize] } else { BC7_SUBSETS3[partition as usize] };
    let subset = |i: usize| -> usize { ((subsets >> (2 * i)) & 3) as usize };
    let anchor = |s: usize| -> usize {
        if s == 0 { 0 } else if m.0 == 2 { BC7_ANCHOR2[partition as usize] as usize } else if s == 1 { BC7_ANCHOR3_A[partition as usize] as usize } else { BC7_ANCHOR3_B[partition as usize] as usize }
    };
    let mut idx = [0i32; 16];
    let mut idx2 = [0i32; 16];
    for i in 0..16usize {
        idx[i] = reader.read(if anchor(subset(i)) == i { m.7 - 1 } else { m.7 });
    }
    if m.8 > 0 {
        for i in 0..16usize {
            idx2[i] = reader.read(if i == 0 { m.8 - 1 } else { m.8 });
        }
    }
    for i in 0..16usize {
        let s = subset(i);
        let mut color_idx = idx[i];
        let mut color_bits = m.7;
        let mut alpha_idx = idx[i];
        let mut alpha_bits = m.7;
        if m.8 > 0 {
            if selection == 0 {
                alpha_idx = idx2[i];
                alpha_bits = m.8;
            } else {
                color_idx = idx2[i];
                color_bits = m.8;
                alpha_idx = idx[i];
                alpha_bits = m.7;
            }
        }
        let e0 = s * 2 * 4;
        let e1 = e0 + 4;
        let wc = bc7_weight(color_bits, color_idx);
        let wa = bc7_weight(alpha_bits, alpha_idx);
        let mut r = bc7_mix(ep[e0], ep[e1], wc);
        let mut g = bc7_mix(ep[e0 + 1], ep[e1 + 1], wc);
        let mut b = bc7_mix(ep[e0 + 2], ep[e1 + 2], wc);
        let mut a = bc7_mix(ep[e0 + 3], ep[e1 + 3], wa);
        match rotation {
            1 => { let t = r; r = a; a = t; }
            2 => { let t = g; g = a; a = t; }
            3 => { let t = b; b = a; a = t; }
            _ => {}
        }
        block[i * 4] = r as u8;
        block[i * 4 + 1] = g as u8;
        block[i * 4 + 2] = b as u8;
        block[i * 4 + 3] = a as u8;
    }
    true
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
        BC7 => {
            if !decode_bc7_block(src, block) {
                return false;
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
/// fallback (unsupported format, bad lengths, null pointers).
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
        BC2 | BC3 | BC5 | BC7 | RXGB => 16,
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

    fn bc7_push(data: &mut [u8; 16], pos: &mut i32, value: i32, bits: i32) {
        for k in 0..bits {
            if (value >> k) & 1 != 0 {
                data[(*pos / 8) as usize] |= 1 << (*pos % 8);
            }
            *pos += 1;
        }
    }

    #[test]
    fn bc7_reserved_mode_transparent() {
        // Eight leading zero mode bits, then a 1: reserved mode -> transparent black.
        let src = [0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut block = [255u8; 64];
        assert!(decode_bc7_block(&src, &mut block));
        assert!(block.iter().all(|b| *b == 0));
    }

    #[test]
    fn bc7_mode0_zero_endpoints_alpha_255() {
        // Mode 0 (first bit 1), partition 0, all endpoints and p-bits zero:
        // colour endpoints expand to 0, alpha bits 0 -> 255, every pixel (0,0,0,255).
        let src = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut block = [0u8; 64];
        assert!(decode_bc7_block(&src, &mut block));
        for i in 0..16 {
            assert_eq!(&block[i * 4..i * 4 + 4], &[0, 0, 0, 255]);
        }
    }

    #[test]
    fn bc7_mode6_anchor_short_index() {
        // Mode 6: black/white endpoints (7-bit), p-bits 0. Pixel 0 uses a
        // 3-bit index (anchor), the rest 4-bit. Index 7 -> weight 30 -> 120,
        // index 15 -> weight 64 -> 255.
        let mut src = [0u8; 16];
        let mut pos = 0;
        bc7_push(&mut src, &mut pos, 0, 6);
        bc7_push(&mut src, &mut pos, 1, 1);
        for _ in 0..3 {
            bc7_push(&mut src, &mut pos, 0, 7);
            bc7_push(&mut src, &mut pos, 127, 7);
        }
        bc7_push(&mut src, &mut pos, 0, 7);
        bc7_push(&mut src, &mut pos, 127, 7);
        bc7_push(&mut src, &mut pos, 0, 1);
        bc7_push(&mut src, &mut pos, 0, 1);
        bc7_push(&mut src, &mut pos, 7, 3);
        for _ in 1..16 {
            bc7_push(&mut src, &mut pos, 15, 4);
        }
        assert_eq!(pos, 128);
        let mut block = [0u8; 64];
        assert!(decode_bc7_block(&src, &mut block));
        assert_eq!(&block[0..4], &[119, 119, 119, 119]);
        assert_eq!(&block[4..8], &[254, 254, 254, 254]);
        // All indices zero -> every pixel is the black endpoint.
        let mut src0 = [0u8; 16];
        let mut pos0 = 0;
        bc7_push(&mut src0, &mut pos0, 0, 6);
        bc7_push(&mut src0, &mut pos0, 1, 1);
        for _ in 0..3 {
            bc7_push(&mut src0, &mut pos0, 0, 7);
            bc7_push(&mut src0, &mut pos0, 127, 7);
        }
        bc7_push(&mut src0, &mut pos0, 0, 7);
        bc7_push(&mut src0, &mut pos0, 127, 7);
        bc7_push(&mut src0, &mut pos0, 0, 1);
        bc7_push(&mut src0, &mut pos0, 0, 1);
        bc7_push(&mut src0, &mut pos0, 0, 3);
        for _ in 1..16 {
            bc7_push(&mut src0, &mut pos0, 0, 4);
        }
        assert!(decode_bc7_block(&src0, &mut block));
        assert!(block.iter().all(|b| *b == 0));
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

}
