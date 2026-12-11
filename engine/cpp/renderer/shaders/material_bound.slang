// Material variant "bound" (renderer milestone M5): the texture and its sampler are resources of
// the material's own ParameterBlock - set 1 holds a Texture2D and a SamplerState. Works on every
// device; this is the path a device without descriptor indexing uses. See material_interface.slang.
import material_interface;

export struct Material : IAlbedoSource
{
    Texture2D albedoTexture;
    SamplerState albedoSampler;

    float4 sampleAlbedo(float2 uv)
    {
        return albedoTexture.Sample(albedoSampler, uv);
    }
};
