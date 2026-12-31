#include "renderer/TextureLoader.hpp"

#include <utility>

#include "AssetName.hpp"
#include "renderer/BuiltinTextures.hpp"
#include "renderer/RenderDevice.hpp"

namespace renderer {

namespace {

std::unexpected<RenderError> Error(std::string detail)
{
    return std::unexpected(RenderError{.code = RenderErrorCode::InitializationFailed, .detail = std::move(detail)});
}

/// Errors of the device itself, as opposed to "this file / this format does not work here".
bool IsDeviceFailure(RenderErrorCode code) noexcept
{
    return code == RenderErrorCode::DeviceLost || code == RenderErrorCode::OutOfMemory;
}

/// One attempt at an image holding `texture`: `levels` levels (0 = the full chain, which is then
/// generated from level 0) and, when generating or when readback is wanted, the extra TransferSrc usage
/// the blits / the copy back need.
std::expected<Image, RenderError>
UploadWithLevels(RenderDevice& device, const TextureData& texture, std::uint32_t levels, bool generate, bool readback)
{
    ImageDesc desc{};
    desc.width = texture.width;
    desc.height = texture.height;
    desc.format = texture.format;
    desc.mipLevels = levels;
    desc.usage = ImageUsage::Sampled | ImageUsage::TransferDst |
                 ((generate || readback) ? ImageUsage::TransferSrc : ImageUsage::None);

    auto image = device.CreateImage(desc);
    if (!image) {
        return std::unexpected(std::move(image.error()));
    }
    for (std::uint32_t level = 0; level < texture.mipLevels; ++level) {
        const auto bytes = texture.Level(level);
        if (auto uploaded = device.UploadImage(*image, bytes.data(), bytes.size(), level); !uploaded) {
            return std::unexpected(std::move(uploaded.error()));
        }
    }
    if (generate) {
        if (auto mips = device.GenerateMips(*image); !mips) {
            return std::unexpected(std::move(mips.error()));
        }
    }
    return image;
}

} // namespace

TextureLoader::TextureLoader(RenderDevice& device, TextureBinaryReader reader)
    : m_device(&device), m_reader(std::move(reader))
{}

std::string TextureLoader::PathFor(std::string_view name)
{
    std::string path;
    path.reserve(kDirectory.size() + name.size() + kExtension.size());
    path.append(kDirectory).append(name).append(kExtension);
    return path;
}

std::expected<Image, RenderError>
TextureLoader::Upload(const TextureData& texture, const TextureLoadOptions& options) const
{
    if (texture.pixels.size() != TexturePixelBytes(texture.width, texture.height, texture.format, texture.mipLevels)) {
        return Error("texture pixel data does not match its size and level count");
    }
    if (texture.width == 0 || texture.height == 0 || texture.mipLevels == 0 ||
        texture.mipLevels > FullMipChainLength(texture.width, texture.height)) {
        return Error("texture size or level count out of range");
    }

    // A stored chain is used as it is; a single stored level may be extended by blitting.
    const bool wantGenerated =
        options.generateMips && texture.mipLevels == 1 && FullMipChainLength(texture.width, texture.height) > 1;
    if (wantGenerated) {
        auto generated = UploadWithLevels(*m_device, texture, 0, true, options.allowReadback);
        if (generated) {
            return generated;
        }
        if (generated.error().code != RenderErrorCode::Unsupported) {
            return generated; // a device failure or a bug, not "this device cannot blit this format"
        }
        // The device cannot create or blit this format with linear filtering: one level is still right.
    }
    return UploadWithLevels(*m_device, texture, texture.mipLevels, false, options.allowReadback);
}

std::expected<LoadedTexture, RenderError>
TextureLoader::Load(std::string_view name, const TextureLoadOptions& options) const
{
    if (!detail::IsValidAssetName(name)) {
        return Error("invalid texture name '" + std::string(name) + "'");
    }

    std::string reason;
    if (m_reader) {
        const std::string path = PathFor(name);
        auto bytes = m_reader(path);
        if (!bytes) {
            reason = path + ": " + bytes.error();
        } else if (auto texture = ParseTextureFile(*bytes); !texture) {
            reason = path + ": " + texture.error();
        } else if (auto image = Upload(*texture, options); image) {
            return LoadedTexture{.image = std::move(*image), .origin = TextureOrigin::Loaded, .fallbackReason = {}};
        } else if (IsDeviceFailure(image.error().code)) {
            return std::unexpected(std::move(image.error()));
        } else {
            reason = path + ": " + image.error().detail;
        }
    }

    const auto builtin = MakeBuiltinTexture(name);
    if (!builtin) {
        return Error(
            "texture '" + std::string(name) + "' not found" + (reason.empty() ? "" : " (" + reason + ")") +
            ", and there is no built-in texture of that name"
        );
    }
    auto image = Upload(*builtin, options);
    if (!image) {
        return std::unexpected(std::move(image.error()));
    }
    return LoadedTexture{
        .image = std::move(*image),
        .origin = TextureOrigin::Builtin,
        .fallbackReason = std::move(reason),
    };
}

} // namespace renderer
