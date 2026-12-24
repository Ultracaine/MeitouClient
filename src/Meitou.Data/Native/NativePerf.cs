using System.Numerics;
using System.Runtime.InteropServices;
using Meitou.Data.World;

namespace Meitou.Data.Native;

/// <summary>
/// Optional native accelerator (<c>native/meitou_perf</c>, Rust <c>cdylib</c>).
/// The kernels transcribe the managed implementations operation-for-operation
/// (integer arithmetic for DDS, IEEE float operations in the same order for
/// the foliage cull), so a hit is bit-identical; a miss falls back to the
/// managed code. The library is probed once: when absent, every call is a
/// no-op and behaviour is unchanged. See <c>docs/perf-native.md</c>.
/// </summary>
public static class NativePerf
{
    /// <summary>
    /// Whether the probe found the library.
    /// </summary>
    static bool s_checked;
    /// <summary>
    /// Whether the library loaded and reported ABI version 1.
    /// </summary>
    static bool s_available;

    /// <summary>
    /// Whether the native library is usable.
    /// </summary>
    public static bool Available
    {
        get
        {
            if (!s_checked)
            {
                s_checked = true;
                try
                {
                    s_available = meitou_perf_version() == 1;
                }
                catch
                {
                    s_available = false;
                }
            }

            return s_available;
        }
    }

    /// <summary>
    /// The library's ABI version, or a thrown <see cref="DllNotFoundException"/>
    /// when it is absent.
    /// </summary>
    [DllImport("meitou_perf")]
    static extern uint meitou_perf_version();

    /// <summary>
    /// Decodes one DDS surface (one depth slice) into <paramref name="rgba"/>.
    /// Returns false when the library is absent or the format is unsupported
    /// (BC7) or the data is too short, so the caller falls back to the
    /// managed <c>DdsDecoder</c>. <paramref name="format"/> is the
    /// <c>DdsFormat</c> declaration value; the channel masks are used only
    /// for <c>Uncompressed</c>.
    /// </summary>
    public static bool TryDecodeDds(int format, int bitCount, uint red, uint green, uint blue, uint alpha,
        bool luminance, ReadOnlySpan<byte> data, int width, int height, Span<byte> rgba)
    {
        if (!Available || rgba.Length < width * height * 4)
            return false;

        unsafe
        {
            fixed (byte* dataPtr = data)
            fixed (byte* outPtr = rgba)
                return meitou_dds_decode(format, bitCount, red, green, blue, alpha, luminance ? (byte)1 : (byte)0,
                    dataPtr, (ulong)data.Length, (ulong)width, (ulong)height, outPtr, (ulong)rgba.Length) == 1;
        }
    }

    /// <summary>
    /// Decodes a DDS surface natively.
    /// </summary>
    [DllImport("meitou_perf")]
    static unsafe extern int meitou_dds_decode(int format, int bitCount, uint red, uint green, uint blue, uint alpha,
        byte luminance, byte* data, ulong dataLength, ulong width, ulong height, byte* destination, ulong outLength);

    /// <summary>
    /// Culls one foliage group, writing the visible and impostor matrices
    /// (fade in <c>M14</c>) and, with <paramref name="record"/>, the in-range
    /// indices and packed values into the caller-sized output spans. Each
    /// output span must hold at least <paramref name="instances"/>.Length
    /// entries. <paramref name="fog"/> is the <c>FogVolumes.WriteCull</c>
    /// array of 10 <see cref="Vector4"/> (valid only when
    /// <paramref name="fogEnabled"/>). Returns false when the library is
    /// absent or the call failed, so the caller falls back to
    /// <c>FoliageCull.CullGroup</c>.
    /// </summary>
    public static bool TryCullGroup(ReadOnlySpan<FoliageInstanceRecord> instances, ReadOnlySpan<Vector4> planes,
        float range, float rangeSquared, float inverseBand, float transition, float inverseTransitionBand, float gain,
        float eyeX, float eyeZ, int parts, bool record, Span<Matrix4x4> visible, Span<Matrix4x4> impostorVisible,
        Span<int> inRange, Span<float> inRangeFade, Span<float> inRangeMesh, Span<float> inRangeImpostor,
        ReadOnlySpan<Vector4> fog, bool fogEnabled, Vector4 near, out int visibleCount, out int impostorCount,
        out int inRangeCount, out int fogCulled)
    {
        visibleCount = impostorCount = inRangeCount = fogCulled = 0;
        if (!Available || visible.Length < instances.Length || impostorVisible.Length < instances.Length
            || inRange.Length < instances.Length || inRangeFade.Length < instances.Length
            || inRangeMesh.Length < instances.Length || inRangeImpostor.Length < instances.Length
            || (fogEnabled && fog.Length < 10))
            return false;

        Span<int> counts = stackalloc int[4];
        unsafe
        {
            Vector4* nearPtr = &near;
            fixed (FoliageInstanceRecord* instancesPtr = instances)
            fixed (Vector4* planesPtr = planes)
            fixed (Matrix4x4* visiblePtr = visible)
            fixed (Matrix4x4* impostorPtr = impostorVisible)
            fixed (int* inRangePtr = inRange)
            fixed (float* fadePtr = inRangeFade)
            fixed (float* meshPtr = inRangeMesh)
            fixed (float* impostorValPtr = inRangeImpostor)
            fixed (Vector4* fogPtr = fog)
            fixed (int* countsPtr = counts)
            {
                int result = meitou_foliage_cull_group(instancesPtr, (ulong)instances.Length, (float*)planesPtr,
                    (ulong)planes.Length, range, rangeSquared, inverseBand, transition, inverseTransitionBand, gain,
                    eyeX, eyeZ, parts, record ? (byte)1 : (byte)0, (float*)visiblePtr, (ulong)visible.Length,
                    (float*)impostorPtr, (ulong)impostorVisible.Length, inRangePtr, (ulong)inRange.Length,
                    fadePtr, meshPtr, impostorValPtr, (float*)fogPtr, fogEnabled ? (byte)1 : (byte)0,
                    (float*)nearPtr, countsPtr);
                if (result != 1)
                    return false;

                visibleCount = counts[0];
                impostorCount = counts[1];
                inRangeCount = counts[2];
                fogCulled = counts[3];
                return true;
            }
        }
    }

    /// <summary>
    /// Culls one foliage group natively.
    /// </summary>
    [DllImport("meitou_perf")]
    static unsafe extern int meitou_foliage_cull_group(FoliageInstanceRecord* instances, ulong instanceCount,
        float* planes, ulong planeCount, float range, float rangeSquared, float inverseBand, float transition,
        float inverseTransitionBand, float gain, float eyeX, float eyeZ, int parts, byte record,
        float* visibleOut, ulong visibleCap, float* impostorOut, ulong impostorCap, int* inRangeOut,
        ulong inRangeCap, float* inRangeFadeOut, float* inRangeMeshOut, float* inRangeImpostorOut,
        float* fog, byte fogEnabled, float* near, int* countsOut);

    /// <summary>
    /// Tests <paramref name="spheres"/> (centre xyz, radius w) against
    /// <paramref name="planes"/> (xyz normal, w offset), writing 1/0 into
    /// <paramref name="destination"/>. Returns false when the library is absent.
    /// </summary>
    public static bool TrySphereVisibleBatch(ReadOnlySpan<Vector4> planes, ReadOnlySpan<Vector4> spheres,
        Span<byte> destination)
    {
        if (!Available || destination.Length < spheres.Length)
            return false;

        unsafe
        {
            fixed (Vector4* planesPtr = planes)
            fixed (Vector4* spheresPtr = spheres)
            fixed (byte* outPtr = destination)
                return meitou_sphere_visible_batch((float*)planesPtr, (ulong)planes.Length, (float*)spheresPtr,
                    (ulong)spheres.Length, outPtr) == 1;
        }
    }

    /// <summary>
    /// Tests spheres against frustum planes natively.
    /// </summary>
    [DllImport("meitou_perf")]
    static unsafe extern int meitou_sphere_visible_batch(float* planes, ulong planeCount, float* spheres,
        ulong sphereCount, byte* destination);

    /// <summary>
    /// Bilinearly interpolates <paramref name="samples"/> (row-major
    /// <paramref name="width"/>Ã—<paramref name="height"/>) at each
    /// <paramref name="queries"/> pair of grid coordinates, clamping to the
    /// grid edges. Returns false when the library is absent.
    /// </summary>
    public static bool TryBilinearF32Batch(ReadOnlySpan<float> samples, int width, int height,
        ReadOnlySpan<float> queries, Span<float> destination)
    {
        if (!Available || width < 2 || height < 2 || destination.Length < queries.Length / 2)
            return false;

        unsafe
        {
            fixed (float* samplesPtr = samples)
            fixed (float* queriesPtr = queries)
            fixed (float* outPtr = destination)
                return meitou_bilinear_f32_batch(samplesPtr, (ulong)width, (ulong)height, queriesPtr,
                    (ulong)(queries.Length / 2), outPtr) == 1;
        }
    }

    /// <summary>
    /// Bilinearly interpolates a float grid natively.
    /// </summary>
    [DllImport("meitou_perf")]
    static unsafe extern int meitou_bilinear_f32_batch(float* samples, ulong width, ulong height, float* queries,
        ulong count, float* destination);
}



