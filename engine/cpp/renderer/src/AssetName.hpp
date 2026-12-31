#ifndef COREVERSE_RENDERER_ASSETNAME_HPP
#define COREVERSE_RENDERER_ASSETNAME_HPP

#include <algorithm>
#include <string_view>

namespace renderer::detail {

/// Whether `name` is a logical asset name the loaders (ShaderLoader, TextureLoader) accept: a relative
/// path of '/'-separated segments, none of them empty, "." or "..", with no leading or trailing '/',
/// no '\\' and no ':'. This keeps a name from escaping the loader's directory ("shaders/", "textures/")
/// whatever the reader behind it does with the path it is given.
[[nodiscard]] inline bool IsValidAssetName(std::string_view name) noexcept
{
    if (name.empty() || name.front() == '/' || name.back() == '/') {
        return false;
    }
    if (name.find_first_of("\\:") != std::string_view::npos) {
        return false;
    }
    // No empty, "." or ".." path segment.
    std::size_t begin = 0;
    while (begin <= name.size()) {
        const std::size_t end = std::min(name.find('/', begin), name.size());
        const std::string_view segment = name.substr(begin, end - begin);
        if (segment.empty() || segment == "." || segment == "..") {
            return false;
        }
        begin = end + 1;
    }
    return true;
}

} // namespace renderer::detail

#endif // COREVERSE_RENDERER_ASSETNAME_HPP
