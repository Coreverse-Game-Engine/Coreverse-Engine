#ifndef COREVERSE_MATH_CV_MATH_QUAT_HPP
#define COREVERSE_MATH_CV_MATH_QUAT_HPP

#include <cmath>

#include "cv-math/Vec.hpp"

namespace cv_math {

/// Rotation quaternion, `x, y, z, w` in memory (w is the scalar part), same as
/// the Rust `Quat`. Angles are in radians.
struct Quat {
    float x = 0.0F;
    float y = 0.0F;
    float z = 0.0F;
    float w = 1.0F;

    friend constexpr bool operator==(const Quat&, const Quat&) = default;

    static constexpr Quat identity() noexcept
    {
        return {.x = 0.0F, .y = 0.0F, .z = 0.0F, .w = 1.0F};
    }

    /// `axis` must be normalized.
    static Quat fromAxisAngle(Vec3 axis, float angle) noexcept
    {
        const float half = angle * 0.5F;
        const float s = std::sin(half);
        return {.x = axis.x * s, .y = axis.y * s, .z = axis.z * s, .w = std::cos(half)};
    }

    static Quat fromRotationX(float angle) noexcept
    {
        return fromAxisAngle({.x = 1.0F, .y = 0.0F, .z = 0.0F}, angle);
    }
    static Quat fromRotationY(float angle) noexcept
    {
        return fromAxisAngle({.x = 0.0F, .y = 1.0F, .z = 0.0F}, angle);
    }
    static Quat fromRotationZ(float angle) noexcept
    {
        return fromAxisAngle({.x = 0.0F, .y = 0.0F, .z = 1.0F}, angle);
    }
};

constexpr float dot(Quat a, Quat b) noexcept
{
    return (a.x * b.x) + (a.y * b.y) + (a.z * b.z) + (a.w * b.w);
}

inline float length(Quat q) noexcept
{
    return std::sqrt(dot(q, q));
}

inline Quat normalize(Quat q) noexcept
{
    const float inv = 1.0F / length(q);
    return {.x = q.x * inv, .y = q.y * inv, .z = q.z * inv, .w = q.w * inv};
}

constexpr Quat conjugate(Quat q) noexcept
{
    return {.x = -q.x, .y = -q.y, .z = -q.z, .w = q.w};
}

/// Hamilton product: `a * b` applies `b` first, then `a`.
constexpr Quat operator*(Quat a, Quat b) noexcept
{
    return {
        .x = (a.w * b.x) + (a.x * b.w) + (a.y * b.z) - (a.z * b.y),
        .y = (a.w * b.y) - (a.x * b.z) + (a.y * b.w) + (a.z * b.x),
        .z = (a.w * b.z) + (a.x * b.y) - (a.y * b.x) + (a.z * b.w),
        .w = (a.w * b.w) - (a.x * b.x) - (a.y * b.y) - (a.z * b.z),
    };
}

/// Rotates `v` by the (unit) quaternion `q`.
constexpr Vec3 rotate(Quat q, Vec3 v) noexcept
{
    const Vec3 u{.x = q.x, .y = q.y, .z = q.z};
    const Vec3 t = cross(u, v) * 2.0F;
    return v + t * q.w + cross(u, t);
}

/// Spherical interpolation along the shortest arc; both inputs must be unit.
inline Quat slerp(Quat a, Quat b, float t) noexcept
{
    float cosTheta = dot(a, b);
    if (cosTheta < 0.0F) {
        b = {.x = -b.x, .y = -b.y, .z = -b.z, .w = -b.w};
        cosTheta = -cosTheta;
    }
    if (cosTheta > 0.9995F) { // nearly parallel: normalized lerp
        return normalize(
            Quat{
                .x = a.x + ((b.x - a.x) * t),
                .y = a.y + ((b.y - a.y) * t),
                .z = a.z + ((b.z - a.z) * t),
                .w = a.w + ((b.w - a.w) * t),
            }
        );
    }
    const float theta = std::acos(cosTheta);
    const float sinTheta = std::sin(theta);
    const float wa = std::sin((1.0F - t) * theta) / sinTheta;
    const float wb = std::sin(t * theta) / sinTheta;
    return {
        .x = (a.x * wa) + (b.x * wb),
        .y = (a.y * wa) + (b.y * wb),
        .z = (a.z * wa) + (b.z * wb),
        .w = (a.w * wa) + (b.w * wb),
    };
}

} // namespace cv_math

#endif // COREVERSE_MATH_CV_MATH_QUAT_HPP
