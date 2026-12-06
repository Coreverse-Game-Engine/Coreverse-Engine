// The seam between the shared textured-mesh shader (textured_core.slang) and the two ways a
// material can reach its texture. The shared shader only knows this interface; each way
// provides the one `Material` struct that implements it, chosen when the SPIR-V is linked
// (Slang "link-time specialization", see generate_builtin_shaders.py):
//
//   material_bound.slang     the Texture2D + SamplerState live in the material's ParameterBlock
//                            (renderer milestone M5; works on every device)
//   material_bindless.slang  the material holds two indices into the global tables of a bindless
//                            descriptor set (milestone M6; needs descriptor indexing, see
//                            RenderDevice::GetBindlessCapabilities())
//
// The shading code - what the pixel looks like once the albedo is known - exists once, in
// textured_core.slang, so the two paths cannot drift apart: a device without bindless support runs
// the M5 variant and draws the same picture.
module material_interface;

public interface IAlbedoSource
{
    float4 sampleAlbedo(float2 uv);
}
