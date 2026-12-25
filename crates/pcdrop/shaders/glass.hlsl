// A piece of glass lying on the screen. `behind` is what the screen shows
// there. Light from it is bent where the glass's edge curves, as by a lens,
// and spread a little everywhere, as by glass that isn't quite clear.

cbuffer Glass : register(b0)
{
    float4 view;   // size in pixels, pixels per unit, opacity
    float4 body;   // middle, half the size, in pixels
    float4 form;   // corner radius, width of the curved edge, thickness, blur
    float4 look;   // 1 for light glass, how much of `behind` is there, shadow, 0
};

Texture2D behind : register(t0);
SamplerState smooth_ : register(s0);

static const float GOLDEN = 2.39996323;
static const int TAPS = 20;

float box(float2 p, float2 half_, float r)
{
    float2 q = abs(p) - half_ + r;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
}

float luma(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }

// Behind the glass at `p`, spread over `radius`. The colours are bent a
// little differently, as by a prism.
float3 through(float2 p, float2 bend, float radius, float split)
{
    // Each tap reads an average as wide as the gaps between them.
    float lod = max(0, log2(radius * 0.55));
    float3 sum = 0;
    float weight = 0;
    [loop] for (int i = 0; i < TAPS; i++)
    {
        float k = (i + 0.5) / TAPS;
        float2 o;
        sincos(i * GOLDEN, o.y, o.x);
        o *= sqrt(k) * radius;
        float w = exp(-2.2 * k);
        float3 c;
        c.r = behind.SampleLevel(smooth_, (p + o + bend * (1 - split)) / view.xy, lod).r;
        c.g = behind.SampleLevel(smooth_, (p + o + bend) / view.xy, lod).g;
        c.b = behind.SampleLevel(smooth_, (p + o + bend * (1 + split)) / view.xy, lod).b;
        sum += c * w;
        weight += w;
    }
    return sum / weight;
}

float4 main(float4 at : SV_Position) : SV_Target
{
    float2 p = at.xy, q = p - body.xy;
    float r = min(form.x, min(body.z, body.w));
    float d = box(q, body.zw, r);
    float cover = saturate(0.5 - d);

    // The shadow, softer and lower than the glass.
    float2 fall = float2(0, 7) * view.z;
    float away = max(0, box(q - fall, body.zw, r));
    float shadow = look.z * exp(-away / (11 * view.z)) * 0.30;
    if (cover <= 0)
        return float4(0, 0, 0, shadow * view.w);

    // Which way is out.
    float2 e = float2(1, 0);
    float2 slope = float2(box(q + e.xy, body.zw, r) - box(q - e.xy, body.zw, r),
                          box(q + e.yx, body.zw, r) - box(q - e.yx, body.zw, r));
    float2 out_ = slope / max(length(slope), 1e-4);

    // The edge is a quarter of a circle, flat on top.
    float edge = max(min(form.y, min(body.z, body.w)), 1);
    float t = saturate(-d / edge);
    float height = sqrt(saturate(1 - (1 - t) * (1 - t)));
    float steep = (1 - t) / max(height, 0.10);
    float3 normal = normalize(float3(out_ * steep, 1));
    float3 ray = refract(float3(0, 0, -1), normal, 1 / 1.5);
    float2 bend = ray.xy / max(-ray.z, 0.2) * form.z * (0.30 + 0.70 * height);

    // Clearer at the edge, where the bending shows.
    float middle = smoothstep(0, 1, t);
    float radius = form.w * lerp(0.10, 1, middle);
    float3 clear = lerp(0.16, 0.90, look.x);
    float3 c = lerp(clear, through(p, bend, radius, 0.045 * (1 - middle)), look.y);

    // Livelier colours, then only as much light and dark as letters allow.
    c = saturate(lerp(luma(c), c, 1.45));
    float3 dark = c * 0.80 + 0.03;
    float3 light = c * 0.70 + 0.27;
    float l = luma(dark);
    float high = lerp(0.80, 0.315, middle);
    dark *= l > high * 0.6 ? (high - high * 0.4 * exp(-(l - high * 0.6) / (high * 0.4))) / max(l, 1e-3) : 1;
    l = luma(light);
    float low = lerp(0.25, 0.62, middle);
    light += max(0, low - l) * 0.9;
    c = lerp(dark, light, look.x);

    // Light from the upper left catches the rim there, and across from it.
    float line_ = exp(-pow((d + 0.9 * view.z) / (0.75 * view.z), 2));
    float glow = exp(d / (5 * view.z));
    float2 sun = normalize(float2(-0.55, -0.84));
    float facing = dot(out_, sun);
    float catch_ = pow(saturate(facing), 1.6) + 0.55 * pow(saturate(-facing), 2.2);
    // On light glass over white a rim of light alone wouldn't be seen.
    float rim = exp(-pow((d + 2.6 * view.z) / (2.2 * view.z), 2));
    c -= rim * 0.10 * look.x * (1 - 0.6 * catch_);
    c += line_ * (0.13 + 0.62 * catch_);
    c += glow * (0.03 + 0.10 * catch_);
    // And a breath of it over the whole face.
    c += (1 - saturate((q.y / body.w + 1) / 2)) * 0.035;

    float a = cover + (1 - cover) * shadow;
    return float4(saturate(c) * cover, a) * view.w;
}
