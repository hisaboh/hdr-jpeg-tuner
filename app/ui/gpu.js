// GPU (WebGPU) renderer for the detail view (ADR 0004).
//
// Rust does the heavy part once per image and effect (tone mapping) and sends 8-bit images.
// The GPU then does what changes while the user moves the controls, so it is instant:
//   HDR = (base + o_sdr) * 2^(lerp(min, max, g^(1/gamma)) * k) - o_hdr   (gain map applied, strength k)
//   SDR = log-domain blend of the camera SDR and the effect at strength t (as tmo::blend_strength)
// Canvases are rgba16float with extended tone mapping, so HDR values above 1.0 show brighter.
// A canvas covers its whole frame; `rect` places the image in it (zoom / pan) and pixels left of
// `split` show the HDR, the rest the SDR (overlay compare, or all of one side).
'use strict';

const GPUView = (() => {
  const SHADER = /* wgsl */ `
struct U {
  gmin: vec4f, gmax: vec4f, gamma: vec4f, osdr: vec4f, ohdr: vec4f,
  rect: vec4f,   // image position and size in canvas pixels
  k: f32, t: f32, split: f32, hasTm: f32,
};
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var smp: sampler;
@group(0) @binding(2) var baseTex: texture_2d<f32>;
@group(0) @binding(3) var gainTex: texture_2d<f32>;
@group(0) @binding(4) var tmTex: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
  return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

fn toLin(c: vec3f) -> vec3f {
  return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}
// extended sRGB encoding (what a 'srgb' float canvas expects; > 1 means brighter than white)
fn toSrgb(c: vec3f) -> vec3f {
  let a = abs(c);
  let e = select(1.055 * pow(a, vec3f(1.0 / 2.4)) - 0.055, a * 12.92, a <= vec3f(0.0031308));
  return sign(c) * e;
}

@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let uv = (pos.xy - u.rect.xy) / u.rect.zw;
  if (any(uv < vec2f(0.0)) || any(uv > vec2f(1.0))) { return vec4f(0.0); }  // the frame shows through
  let base = toLin(textureSampleLevel(baseTex, smp, uv, 0.0).rgb);
  if (pos.x < u.split) {
    // HDR: the gain map applied at strength k
    var g = clamp(textureSampleLevel(gainTex, smp, uv, 0.0).rgb, vec3f(0.0), vec3f(1.0));
    g = pow(g, 1.0 / u.gamma.rgb);
    let logb = mix(u.gmin.rgb, u.gmax.rgb, g);
    let hdr = max((base + u.osdr.rgb) * exp2(logb * u.k) - u.ohdr.rgb, vec3f(0.0));
    return vec4f(toSrgb(hdr), 1.0);
  }
  // SDR: blend in log space between the camera SDR (t = 0) and the effect (t = 1)
  if (u.hasTm < 0.5) { return vec4f(toSrgb(base), 1.0); }
  let tm = toLin(textureSampleLevel(tmTex, smp, uv, 0.0).rgb);
  let eps = 1.0 / 64.0;
  let la = log2(base + eps);
  let lb = log2(tm + eps);
  let o = clamp(exp2(la + u.t * (lb - la)) - eps, vec3f(0.0), vec3f(1.0));
  return vec4f(toSrgb(o), 1.0);
}`;

  let device = null, pipeline = null, sampler = null, format = 'rgba16float';
  const canvases = new Map();  // canvas -> context

  async function init() {
    if (!navigator.gpu) return false;
    try {
      const adapter = await navigator.gpu.requestAdapter();
      if (!adapter) return false;
      device = await adapter.requestDevice();
      const module = device.createShaderModule({ code: SHADER });
      pipeline = device.createRenderPipeline({
        layout: 'auto',
        vertex: { module, entryPoint: 'vs' },
        fragment: { module, entryPoint: 'fs', targets: [{ format }] },
        primitive: { topology: 'triangle-list' },
      });
      sampler = device.createSampler({ magFilter: 'linear', minFilter: 'linear' });
      device.lost.then(() => { device = null; });
      return true;
    } catch (e) {
      console.warn('WebGPU unavailable', e);
      device = null;
      return false;
    }
  }

  function attach(canvas) {
    const ctx = canvas.getContext('webgpu');
    ctx.configure({ device, format, toneMapping: { mode: 'extended' }, colorSpace: 'srgb', alphaMode: 'premultiplied' });
    canvases.set(canvas, ctx);
  }

  /** Load an image URL into a texture (raw 8-bit values; decoded to linear in the shader). */
  async function texture(url) {
    // its own URL: WebKit does not answer a fetch and an <img> asking for the same h2s:// URL at
    // the same time (the thumbnails show these very images); Rust serves both from one cache
    const res = await fetch(`${url}?gpu`);
    if (!res.ok) throw new Error(await res.text());
    const bmp = await createImageBitmap(await res.blob(), { colorSpaceConversion: 'none', premultiplyAlpha: 'none', imageOrientation: 'from-image' });
    const tex = device.createTexture({
      size: [bmp.width, bmp.height],
      format: 'rgba8unorm',
      usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.RENDER_ATTACHMENT,
    });
    device.queue.copyExternalImageToTexture({ source: bmp }, { texture: tex }, [bmp.width, bmp.height]);
    bmp.close();
    return tex;
  }

  /**
   * Draw into a canvas. p: { base, gain, tm, info, k, t, cw, ch, rect: [x, y, w, h], split }
   * (canvas size, image rectangle and divider in canvas pixels).
   */
  function draw(canvas, p) {
    const ctx = canvases.get(canvas);
    if (!device || !ctx || !p.base) return;
    if (canvas.width !== p.cw || canvas.height !== p.ch) {
      canvas.width = p.cw;
      canvas.height = p.ch;
    }
    const m = p.info;
    const v4 = (a) => [a[0], a[1], a[2], 0];
    const data = new Float32Array([
      ...v4(m.gain_min), ...v4(m.gain_max), ...v4(m.gamma), ...v4(m.offset_sdr), ...v4(m.offset_hdr),
      ...p.rect, p.k, p.t, p.split, p.tm ? 1 : 0,
    ]);
    const ubuf = device.createBuffer({ size: data.byteLength, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    device.queue.writeBuffer(ubuf, 0, data);
    const bind = device.createBindGroup({
      layout: pipeline.getBindGroupLayout(0),
      entries: [
        { binding: 0, resource: { buffer: ubuf } },
        { binding: 1, resource: sampler },
        { binding: 2, resource: p.base.createView() },
        { binding: 3, resource: (p.gain || p.base).createView() },
        { binding: 4, resource: (p.tm || p.base).createView() },
      ],
    });
    const enc = device.createCommandEncoder();
    const pass = enc.beginRenderPass({
      colorAttachments: [{ view: ctx.getCurrentTexture().createView(), loadOp: 'clear', storeOp: 'store', clearValue: [0, 0, 0, 0] }],
    });
    pass.setPipeline(pipeline);
    pass.setBindGroup(0, bind);
    pass.draw(3);
    pass.end();
    device.queue.submit([enc.finish()]);
    ubuf.destroy();
  }

  return { init, attach, texture, draw, get ok() { return !!device; } };
})();
