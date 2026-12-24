#pragma once
/* meitou_perf — native accelerator for MeitouClient (Rust cdylib).
 * ABI version 1. All functions return 1 on success, 0 on fallback
 * (unsupported format, bad lengths, null pointers). See docs/perf-native.md. */

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

uint32_t meitou_perf_version(void);

/* DDS decode: format is the DdsFormat declaration value
 * (0 Bc1, 1 Bc2, 2 Bc3, 3 Bc4, 4 Bc5, 5 Bc7, 6 Rxgb, 7 Uncompressed).
 * BC7 returns 0 (managed fallback). Channel masks are used only for Uncompressed. */
int meitou_dds_decode(int format, int bit_count, uint32_t red, uint32_t green,
    uint32_t blue, uint32_t alpha, uint8_t luminance,
    const uint8_t *data, size_t data_len, size_t width, size_t height,
    uint8_t *out, size_t out_len);

/* Frustum sphere batch: planes are plane_count x 4 floats (xyz normal, w),
 * spheres are sphere_count x 4 floats (centre xyz, radius w), out is
 * sphere_count bytes of 1/0. */
int meitou_sphere_visible_batch(const float *planes, size_t plane_count,
    const float *spheres, size_t sphere_count, uint8_t *out);

/* Foliage group cull. InstanceRecord: transform[16], sphere[4], ground[4]
 * (96 bytes). Outputs are caller-sized spans (capacity >= instance_count).
 * fog is 10 Vector4 (FogVolumes.WriteCull layout), valid only when
 * fog_enabled != 0. counts_out: [visible, impostor, in_range, fog_culled]. */
int meitou_foliage_cull_group(const void *instances, size_t instance_count,
    const float *planes, size_t plane_count,
    float range, float range_squared, float inverse_band, float transition,
    float inverse_transition_band, float gain, float eye_x, float eye_z,
    int parts, uint8_t record,
    float *visible_out, size_t visible_cap, float *impostor_out, size_t impostor_cap,
    int32_t *in_range_out, size_t in_range_cap, float *in_range_fade_out,
    float *in_range_mesh_out, float *in_range_impostor_out,
    const float *fog, uint8_t fog_enabled, const float *near, int32_t *counts_out);

/* Bilinear batch over a row-major float grid: queries are count x 2 (u, v). */
int meitou_bilinear_f32_batch(const float *samples, size_t width, size_t height,
    const float *queries, size_t count, float *out);

#ifdef __cplusplus
}
#endif
