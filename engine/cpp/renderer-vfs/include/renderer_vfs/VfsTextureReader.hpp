#ifndef COREVERSE_RENDERER_VFS_RENDERER_VFS_VFSTEXTUREREADER_HPP
#define COREVERSE_RENDERER_VFS_RENDERER_VFS_VFSTEXTUREREADER_HPP

#include <string_view>

#include "cv-ffi/Vfs.hpp"
#include "renderer/TextureLoader.hpp"

namespace renderer_vfs {

/// A renderer::TextureBinaryReader that reads through the VFS: the path TextureLoader asks for
/// ("textures/<n>.cvtex") is taken relative to `root`.
///
/// Textures are assets the game ships, so the default is Root::Assets - the packed root: loose files
/// under <project>/Assets/textures/ in Development mode, entries of the archive in Release mode - the same
/// root MakeVfsShaderReader() reads shaders from.
///
/// The VFS must be initialized (cv_ffi::vfs::Init) before the reader is used; until then every read fails
/// with the VFS's error, which TextureLoader turns into a fallback to the built-in texture
/// (LoadedTexture::fallbackReason) - not into a crash.
[[nodiscard]] inline renderer::TextureBinaryReader
MakeVfsTextureReader(cv_ffi::vfs::Root root = cv_ffi::vfs::Root::Assets)
{
    return [root](std::string_view path) { return cv_ffi::vfs::ReadBytes(root, path); };
}

} // namespace renderer_vfs

#endif // COREVERSE_RENDERER_VFS_RENDERER_VFS_VFSTEXTUREREADER_HPP
