#ifndef COREVERSE_MATH_CV_MATH_MAT4_HPP
#define COREVERSE_MATH_CV_MATH_MAT4_HPP

#include <array>
#include <bit>
#include <cmath>
#include <optional>

#include "cv-math/Quat.hpp"
#include "cv-math/Vec.hpp"

namespace cv_math {

/// 4x4 matrix, column-major, column vectors - the layout of GLSL's `mat4` and
/// of the Rust `Mat4`: `cols[c]` is column `c`, element (row r, column c) is
/// `cols[c][r]`, and a transform keeps its translation in `cols[3]`.
/// `a * b` applies `b` first, then `a`. Angles are in radians.
///
/// Projection conventions match `Mat4::perspective_rh` in the Rust crate:
/// right-handed view space (camera looks down -Z), clip-space depth 0..1, and
/// no Y flip (+Y is up in clip space; Vulkan's Y-down is handled with a
/// negative viewport height by the renderer).
struct Mat4 {
    Vec4 cols[4] = {
        {.x = 1.0F, .y = 0.0F, .z = 0.0F, .w = 0.0F},
        {.x = 0.0F, .y = 1.0F, .z = 0.0F, .w = 0.0F},
        {.x = 0.0F, .y = 0.0F, .z = 1.0F, .w = 0.0F},
        {.x = 0.0F, .y = 0.0F, .z = 0.0F, .w = 1.0F},
    };

    static constexpr Mat4 identity() noexcept
    {
        return {};
    }

    static constexpr Mat4 fromCols(Vec4 c0, Vec4 c1, Vec4 c2, Vec4 c3) noexcept
    {
        Mat4 m;
        m.cols[0] = c0;
        m.cols[1] = c1;
        m.cols[2] = c2;
        m.cols[3] = c3;
        return m;
    }

    static constexpr Mat4 fromTranslation(Vec3 t) noexcept
    {
        return fromCols(
            {.x = 1, .y = 0, .z = 0, .w = 0},
            {.x = 0, .y = 1, .z = 0, .w = 0},
            {.x = 0, .y = 0, .z = 1, .w = 0},
            {.x = t.x, .y = t.y, .z = t.z, .w = 1}
        );
    }

    static constexpr Mat4 fromScale(Vec3 s) noexcept
    {
        return fromCols(
            {.x = s.x, .y = 0, .z = 0, .w = 0},
            {.x = 0, .y = s.y, .z = 0, .w = 0},
            {.x = 0, .y = 0, .z = s.z, .w = 0},
            {.x = 0, .y = 0, .z = 0, .w = 1}
        );
    }

    static Mat4 fromRotationX(float angle) noexcept
    {
        const float c = std::cos(angle);
        const float s = std::sin(angle);
        return fromCols(
            {.x = 1, .y = 0, .z = 0, .w = 0},
            {.x = 0, .y = c, .z = s, .w = 0},
            {.x = 0, .y = -s, .z = c, .w = 0},
            {.x = 0, .y = 0, .z = 0, .w = 1}
        );
    }

    static Mat4 fromRotationY(float angle) noexcept
    {
        const float c = std::cos(angle);
        const float s = std::sin(angle);
        return fromCols(
            {.x = c, .y = 0, .z = -s, .w = 0},
            {.x = 0, .y = 1, .z = 0, .w = 0},
            {.x = s, .y = 0, .z = c, .w = 0},
            {.x = 0, .y = 0, .z = 0, .w = 1}
        );
    }

    static Mat4 fromRotationZ(float angle) noexcept
    {
        const float c = std::cos(angle);
        const float s = std::sin(angle);
        return fromCols(
            {.x = c, .y = s, .z = 0, .w = 0},
            {.x = -s, .y = c, .z = 0, .w = 0},
            {.x = 0, .y = 0, .z = 1, .w = 0},
            {.x = 0, .y = 0, .z = 0, .w = 1}
        );
    }

    /// `axis` must be normalized.
    static Mat4 fromAxisAngle(Vec3 axis, float angle) noexcept
    {
        const float c = std::cos(angle);
        const float s = std::sin(angle);
        const float t = 1.0F - c;
        const Vec3 a = axis;
        return fromCols(
            {.x = (t * a.x * a.x) + c, .y = (t * a.x * a.y) + (s * a.z), .z = (t * a.x * a.z) - (s * a.y), .w = 0.0F},
            {.x = (t * a.x * a.y) - (s * a.z), .y = (t * a.y * a.y) + c, .z = (t * a.y * a.z) + (s * a.x), .w = 0.0F},
            {.x = (t * a.x * a.z) + (s * a.y), .y = (t * a.y * a.z) - (s * a.x), .z = (t * a.z * a.z) + c, .w = 0.0F},
            {.x = 0.0F, .y = 0.0F, .z = 0.0F, .w = 1.0F}
        );
    }

    /// Rotation matrix of a unit quaternion.
    static constexpr Mat4 fromQuat(Quat q) noexcept
    {
        const float x2 = q.x + q.x;
        const float y2 = q.y + q.y;
        const float z2 = q.z + q.z;
        const float xx = q.x * x2;
        const float xy = q.x * y2;
        const float xz = q.x * z2;
        const float yy = q.y * y2;
        const float yz = q.y * z2;
        const float zz = q.z * z2;
        const float wx = q.w * x2;
        const float wy = q.w * y2;
        const float wz = q.w * z2;
        return fromCols(
            {.x = 1.0F - (yy + zz), .y = xy + wz, .z = xz - wy, .w = 0.0F},
            {.x = xy - wz, .y = 1.0F - (xx + zz), .z = yz + wx, .w = 0.0F},
            {.x = xz + wy, .y = yz - wx, .z = 1.0F - (xx + yy), .w = 0.0F},
            {.x = 0.0F, .y = 0.0F, .z = 0.0F, .w = 1.0F}
        );
    }

    /// `T * R * S`: scale first, then rotate, then translate.
    static constexpr Mat4 fromScaleRotationTranslation(Vec3 scale, Quat rotation, Vec3 translation) noexcept
    {
        const Mat4 r = fromQuat(rotation);
        return fromCols(
            {.x = r.cols[0].x * scale.x, .y = r.cols[0].y * scale.x, .z = r.cols[0].z * scale.x, .w = 0.0F},
            {.x = r.cols[1].x * scale.y, .y = r.cols[1].y * scale.y, .z = r.cols[1].z * scale.y, .w = 0.0F},
            {.x = r.cols[2].x * scale.z, .y = r.cols[2].y * scale.z, .z = r.cols[2].z * scale.z, .w = 0.0F},
            {.x = translation.x, .y = translation.y, .z = translation.z, .w = 1.0F}
        );
    }

    /// Right-handed view matrix looking from `eye` towards `center`.
    static Mat4 lookAtRh(Vec3 eye, Vec3 center, Vec3 up) noexcept
    {
        const Vec3 forward = normalize(center - eye);
        const Vec3 side = normalize(cross(forward, up));
        const Vec3 u = cross(side, forward);
        return fromCols(
            {.x = side.x, .y = u.x, .z = -forward.x, .w = 0.0F},
            {.x = side.y, .y = u.y, .z = -forward.y, .w = 0.0F},
            {.x = side.z, .y = u.z, .z = -forward.z, .w = 0.0F},
            {.x = -dot(side, eye), .y = -dot(u, eye), .z = dot(forward, eye), .w = 1.0F}
        );
    }

    /// Right-handed perspective projection, clip-space depth 0..1: view-space
    /// `z = -zNear` maps to depth 0 and `z = -zFar` to 1. `fovY` is the
    /// vertical field of view in radians, `aspect` is width / height.
    static Mat4 perspectiveRh(float fovY, float aspect, float zNear, float zFar) noexcept
    {
        const float half = fovY * 0.5F;
        const float h = std::cos(half) / std::sin(half);
        const float w = h / aspect;
        const float r = zFar / (zNear - zFar);
        return fromCols(
            {.x = w, .y = 0, .z = 0, .w = 0},
            {.x = 0, .y = h, .z = 0, .w = 0},
            {.x = 0, .y = 0, .z = r, .w = -1.0F},
            {.x = 0, .y = 0, .z = r * zNear, .w = 0}
        );
    }

    /// Pointer to the 16 floats, column 0 first (what a GPU upload wants).
    [[nodiscard]] const float* data() const noexcept
    {
        return &cols[0].x;
    }
    [[nodiscard]] float* data() noexcept
    {
        return &cols[0].x;
    }
};

constexpr Vec4 operator*(const Mat4& m, Vec4 v) noexcept
{
    return m.cols[0] * v.x + m.cols[1] * v.y + m.cols[2] * v.z + m.cols[3] * v.w;
}

constexpr Mat4 operator*(const Mat4& a, const Mat4& b) noexcept
{
    return Mat4::fromCols(a * b.cols[0], a * b.cols[1], a * b.cols[2], a * b.cols[3]);
}

/// Transforms a point (w = 1) by an affine matrix, without the divide by w.
constexpr Vec3 transformPoint3(const Mat4& m, Vec3 p) noexcept
{
    const Vec4 r = m * Vec4{.x = p.x, .y = p.y, .z = p.z, .w = 1.0F};
    return {.x = r.x, .y = r.y, .z = r.z};
}

/// Transforms a point and divides by w (use for projection matrices).
constexpr Vec3 projectPoint3(const Mat4& m, Vec3 p) noexcept
{
    const Vec4 r = m * Vec4{.x = p.x, .y = p.y, .z = p.z, .w = 1.0F};
    return {.x = r.x / r.w, .y = r.y / r.w, .z = r.z / r.w};
}

constexpr Mat4 transpose(const Mat4& m) noexcept
{
    const Vec4 c0 = m.cols[0];
    const Vec4 c1 = m.cols[1];
    const Vec4 c2 = m.cols[2];
    const Vec4 c3 = m.cols[3];
    return Mat4::fromCols(
        {.x = c0.x, .y = c1.x, .z = c2.x, .w = c3.x},
        {.x = c0.y, .y = c1.y, .z = c2.y, .w = c3.y},
        {.x = c0.z, .y = c1.z, .z = c2.z, .w = c3.z},
        {.x = c0.w, .y = c1.w, .z = c2.w, .w = c3.w}
    );
}

/// General 4x4 inverse; `std::nullopt` for a singular matrix (determinant
/// zero, NaN or infinite), like the Rust `Mat4::inverse`.
inline std::optional<Mat4> inverse(const Mat4& matrix) noexcept
{
    const auto m = std::bit_cast<std::array<float, 16>>(matrix);
    float inv[16];

    inv[0] = (m[5] * m[10] * m[15]) - (m[5] * m[11] * m[14]) - (m[9] * m[6] * m[15]) + (m[9] * m[7] * m[14]) +
             (m[13] * m[6] * m[11]) - (m[13] * m[7] * m[10]);
    inv[4] = (-m[4] * m[10] * m[15]) + (m[4] * m[11] * m[14]) + (m[8] * m[6] * m[15]) - (m[8] * m[7] * m[14]) -
             (m[12] * m[6] * m[11]) + (m[12] * m[7] * m[10]);
    inv[8] = (m[4] * m[9] * m[15]) - (m[4] * m[11] * m[13]) - (m[8] * m[5] * m[15]) + (m[8] * m[7] * m[13]) +
             (m[12] * m[5] * m[11]) - (m[12] * m[7] * m[9]);
    inv[12] = (-m[4] * m[9] * m[14]) + (m[4] * m[10] * m[13]) + (m[8] * m[5] * m[14]) - (m[8] * m[6] * m[13]) -
              (m[12] * m[5] * m[10]) + (m[12] * m[6] * m[9]);
    inv[1] = (-m[1] * m[10] * m[15]) + (m[1] * m[11] * m[14]) + (m[9] * m[2] * m[15]) - (m[9] * m[3] * m[14]) -
             (m[13] * m[2] * m[11]) + (m[13] * m[3] * m[10]);
    inv[5] = (m[0] * m[10] * m[15]) - (m[0] * m[11] * m[14]) - (m[8] * m[2] * m[15]) + (m[8] * m[3] * m[14]) +
             (m[12] * m[2] * m[11]) - (m[12] * m[3] * m[10]);
    inv[9] = (-m[0] * m[9] * m[15]) + (m[0] * m[11] * m[13]) + (m[8] * m[1] * m[15]) - (m[8] * m[3] * m[13]) -
             (m[12] * m[1] * m[11]) + (m[12] * m[3] * m[9]);
    inv[13] = (m[0] * m[9] * m[14]) - (m[0] * m[10] * m[13]) - (m[8] * m[1] * m[14]) + (m[8] * m[2] * m[13]) +
              (m[12] * m[1] * m[10]) - (m[12] * m[2] * m[9]);
    inv[2] = (m[1] * m[6] * m[15]) - (m[1] * m[7] * m[14]) - (m[5] * m[2] * m[15]) + (m[5] * m[3] * m[14]) +
             (m[13] * m[2] * m[7]) - (m[13] * m[3] * m[6]);
    inv[6] = (-m[0] * m[6] * m[15]) + (m[0] * m[7] * m[14]) + (m[4] * m[2] * m[15]) - (m[4] * m[3] * m[14]) -
             (m[12] * m[2] * m[7]) + (m[12] * m[3] * m[6]);
    inv[10] = (m[0] * m[5] * m[15]) - (m[0] * m[7] * m[13]) - (m[4] * m[1] * m[15]) + (m[4] * m[3] * m[13]) +
              (m[12] * m[1] * m[7]) - (m[12] * m[3] * m[5]);
    inv[14] = (-m[0] * m[5] * m[14]) + (m[0] * m[6] * m[13]) + (m[4] * m[1] * m[14]) - (m[4] * m[2] * m[13]) -
              (m[12] * m[1] * m[6]) + (m[12] * m[2] * m[5]);
    inv[3] = (-m[1] * m[6] * m[11]) + (m[1] * m[7] * m[10]) + (m[5] * m[2] * m[11]) - (m[5] * m[3] * m[10]) -
             (m[9] * m[2] * m[7]) + (m[9] * m[3] * m[6]);
    inv[7] = (m[0] * m[6] * m[11]) - (m[0] * m[7] * m[10]) - (m[4] * m[2] * m[11]) + (m[4] * m[3] * m[10]) +
             (m[8] * m[2] * m[7]) - (m[8] * m[3] * m[6]);
    inv[11] = (-m[0] * m[5] * m[11]) + (m[0] * m[7] * m[9]) + (m[4] * m[1] * m[11]) - (m[4] * m[3] * m[9]) -
              (m[8] * m[1] * m[7]) + (m[8] * m[3] * m[5]);
    inv[15] = (m[0] * m[5] * m[10]) - (m[0] * m[6] * m[9]) - (m[4] * m[1] * m[10]) + (m[4] * m[2] * m[9]) +
              (m[8] * m[1] * m[6]) - (m[8] * m[2] * m[5]);

    const float det = (m[0] * inv[0]) + (m[1] * inv[4]) + (m[2] * inv[8]) + (m[3] * inv[12]);
    if (det == 0.0F || !std::isfinite(det)) {
        return std::nullopt;
    }

    const float invDet = 1.0F / det;
    std::array<float, 16> out{};
    for (int i = 0; i < 16; ++i) {
        out[i] = inv[i] * invDet;
    }
    return std::bit_cast<Mat4>(out);
}

} // namespace cv_math

#endif // COREVERSE_MATH_CV_MATH_MAT4_HPP
