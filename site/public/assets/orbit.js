// The bearing block uses millimetres, Z up, and a fixed orthographic studio camera.
// Only interactive changes request a frame. No controls, fonts or shaders are fetched.
const rad = Math.PI / 180;
const clamp = (x, lo, hi) => Math.min(hi, Math.max(lo, x));

// Binary STL is a triangle soup. Share matching vertices on smooth surfaces, keeping
// distinct normals on either side of machining edges. The 1 µm grid is only a hash.
function readBlock(bytes) {
  const src = new DataView(bytes);
  const faces = src.getUint32(80, true);
  if (!faces || faces > 500000 || src.byteLength !== 84 + 50 * faces)
    throw new Error("Invalid bearing block STL");
  const data = new Float32Array(faces * 18);
  const indices = new Uint32Array(faces * 3);
  const heads = new Map();
  const next = new Uint32Array(faces * 3);
  let size = 0, count = 0;
  const f = offset => src.getFloat32(offset, true);
  for (let at = 84; at < bytes.byteLength; at += 50) {
    const a = f(at), b = f(at + 4), c = f(at + 8);
    if (!(a*a + b*b + c*c > .9)) continue; // Zero-area facets have no normal.
    for (let i = at + 12; i < at + 48; i += 12) {
      const x = f(i), y = f(i + 4), z = f(i + 8);
      const key = (Math.round(x * 1000) * 131072 + Math.round(y * 1000)) * 131072 + Math.round(z * 1000);
      let id = heads.get(key) || 0;
      while (id) {
        const j = (id - 1) * 6;
        const u = data[j+3], v = data[j+4], w = data[j+5];
        if (data[j] === x && data[j+1] === y && data[j+2] === z &&
            a*u + b*v + c*w > .883 * Math.sqrt(u*u + v*v + w*w)) break;
        id = next[id - 1];
      }
      if (!id) {
        id = ++size;
        next[id - 1] = heads.get(key) || 0;
        heads.set(key, id);
        const j = (id - 1) * 6;
        data[j] = x; data[j+1] = y; data[j+2] = z;
      }
      const j = (id - 1) * 6;
      data[j+3] += a; data[j+4] += b; data[j+5] += c;
      indices[count++] = id - 1;
    }
  }
  if (!count) throw new Error("Empty bearing block");
  return { vertices: data.subarray(0, size * 6), indices: indices.subarray(0, count) };
}

// Camera, shadow projection, and lighting all use the same world coordinates.
const vertex = `#version 300 es
layout(location=0) in vec3 position;
layout(location=1) in vec3 normal;
uniform mat3 basis;
out vec3 world, surface;
void main() {
  world = position;
  surface = normalize(normal);
  gl_Position = vec4(basis * (world - vec3(0,0,33)), 1.);
}`;

const fragment = `#version 300 es
precision highp float;
precision highp sampler2DShadow;
in vec3 world, surface;
uniform vec3 eye;
uniform mat3 lamp;
uniform bool ground;
uniform sampler2DShadow depthMap;
out vec4 pixel;
const vec3 paper = vec3(248.,249.,247.) / 255.;
const vec3 sun = normalize(vec3(-85,-120,195));

float lightAt(vec3 p, vec3 normal, float spread) {
  vec3 coord = (lamp * (p + normal * .65)) * .5 + .5;
  coord.z -= .001;
  float total = 0.;
  vec2 ray = vec2(spread / 230.,0.);
  for (int i=0; i<12; ++i) {
    vec2 uv = coord.xy + ray * sqrt((float(i)+.5)/12.);
    total += texture(depthMap, vec3(uv,coord.z));
    ray = mat2(-.7374,.6755,-.6755,-.7374) * ray;
  }
  return total / 12.;
}

float shine(vec3 normal, vec3 light, float power) {
  return pow(max(dot(normal, normalize(eye + light)), 0.), power);
}

// A simplified distance field around the two gussets, web and seat approximates
// soft ambient occlusion. It affects shading only. The actual silhouette is the STL.
float clearance(vec3 p) {
  float r = length(p.xz - vec2(0,53));
  float seat = min(max(r-31.,abs(p.y)-18.),max(r-25.,abs(p.y)-21.5));
  seat = max(seat, min(20.5-r,max(16.-r,abs(p.y)-18.5)));
  vec3 rib = vec3(abs(abs(p.x)-21.)-4.,abs(p.y)-30.+clamp((p.z-13.)*.484,0.,15.),abs(p.z-27.)-17.);
  float brace = length(max(rib,0.));
  float web = max(max(abs(p.x)-38.+clamp((p.z-9.)*.217,0.,10.),abs(p.y)-11.),abs(p.z-32.)-23.);
  web = max(web, 13.-length(p.xz-vec2(0,7)));
  web = max(web, 16.-r);
  return min(min(seat,brace),min(web,p.z-11.));
}

float pocket(vec3 p, vec3 n, float radius) {
  return clamp(1. - clearance(p + n*radius)/radius, 0., 1.);
}

void main() {
  vec3 n = normalize(surface);
  if (ground) {
    // Contact shadow at the rounded rectangular base and soft falloff further out.
    vec2 q = abs(world.xy) - vec2(46.,25.);
    float d = max(0., length(max(q,0.)) + min(max(q.x,q.y),0.) - 10.);
    float contact = .20 * exp(-d*.45) + .10 * exp(-d*.08);
    float shade = (1. - lightAt(world, n, 7.)) * .07 * exp(-d*.04);
    pixel = vec4(paper - (contact + shade) * vec3(.9,.99,1.) * smoothstep(.0,.18,eye.z), 1.);
    return;
  }

  // Blend away sub-pixel print layers at a distance to avoid banding as the part moves.
  float row = world.z / .29;
  float ridge = sin(6.2831853 * row) * (1. - smoothstep(.24,.70,fwidth(row)));
  float grain = fract(52.982 * fract(dot(gl_FragCoord.xy,vec2(.06711,.00584)))) - .5;
  n = normalize(n + (vec3(0,0,1) - n.z*n) * (.043*ridge + .019*grain));
  vec3 fill = normalize(vec3(170,-55,75));
  vec3 rim = normalize(vec3(45,120,140));
  float key = lightAt(world, n, 1.85);
  float diffuse = .41 + .17*n.z + .65*key*max(0.,dot(n,sun))
                + .25*max(0.,dot(n,fill)) + .32*max(0.,dot(n,rim));
  float spec = .18*key*shine(n,sun,15.) + .09*shine(n,fill,22.) + .21*shine(n,rim,18.);
  float fresnel = pow(1. - clamp(dot(eye,n),0.,1.), 3.);
  float occlusion = 0.;
  if (world.z >= 10.99) {
    occlusion = .15*pocket(world,n,4.) + .18*pocket(world,n,11.) + .10*pocket(world,n,23.);
  }
  float bolt = 1. - smoothstep(7.,9.,length(abs(world.xy)-vec2(43,22)));
  occlusion += bolt * .34 * (1.-smoothstep(3.,11.,world.z));
  vec3 base = vec3(1.035,.35,.115);
  vec3 color = base * (sqrt(max(.02,diffuse)) + .012*ridge) + vec3(1.,.91,.83) * (spec + .12*fresnel);
  color *= 1. - occlusion;
  pixel = vec4(color + .012*grain,1.);
}`;

function camera(yaw, tilt, x, y) {
  const a = Math.sin(yaw), b = Math.cos(yaw), c = Math.sin(tilt), d = Math.cos(tilt);
  const eye = [a*d,-b*d,c];
  return {
    eye,
    basis: [b*x,-a*c*y,-eye[0]/180, a*x,b*c*y,-eye[1]/180, 0,d*y,-eye[2]/180],
  };
}

function renderer(gl, mesh) {
  const cleanup = [];
  function add(kind) {
    const obj = gl['create'+kind]();
    cleanup.push(() => gl['delete'+kind](obj));
    return obj;
  }
  const dispose = () => {
    gl.useProgram(null);
    gl.bindVertexArray(null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    for (const release of cleanup.splice(0).reverse()) release();
  };
  function program(source) {
    const p = add('Program');
    for (const [type, text] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, source]]) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, text);
      gl.compileShader(shader);
      gl.attachShader(p, shader);
      gl.deleteShader(shader);
    }
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
      const errors = gl.getAttachedShaders(p).map(shader => gl.getShaderInfoLog(shader));
      throw new Error(errors.join(' ') || gl.getProgramInfoLog(p));
    }
    return p;
  }

  try {
    const lightPass = program('#version 300 es\nprecision highp float; void main() {}');
    const scene = program(fragment);
    const uniform = name => gl.getUniformLocation(scene, name);
    const basis = uniform('basis'), eye = uniform('eye'), ground = uniform('ground');
    const block = add('VertexArray');
    gl.bindVertexArray(block);
    gl.bindBuffer(gl.ARRAY_BUFFER, add('Buffer'));
    gl.bufferData(gl.ARRAY_BUFFER, mesh.vertices, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 24, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 24, 12);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, add('Buffer'));
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, mesh.indices, gl.STATIC_DRAW);
    function drawPart() {
      gl.bindVertexArray(block);
      gl.drawElements(gl.TRIANGLES, mesh.indices.length, gl.UNSIGNED_INT, 0);
    }
    const floor = add('VertexArray');
    gl.bindVertexArray(floor);
    gl.bindBuffer(gl.ARRAY_BUFFER, add('Buffer'));
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-130,-130,0,130,-130,0,-130,130,0,130,130,0]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
    gl.vertexAttrib3f(1, 0, 0, 1);

    // The model and light are fixed. Render the depth map just once.
    const lamp = camera(Math.atan2(-85,120), Math.atan2(195,Math.hypot(85,120)), 1/115, 1/115);
    const size = 1024;
    const target = gl.TEXTURE_2D;
    const shadow = add('Texture');
    gl.bindTexture(target, shadow);
    gl.texStorage2D(target, 1, gl.DEPTH_COMPONENT24, size, size);
    gl.texParameteri(target, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(target, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(target, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(target, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(target, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
    gl.bindFramebuffer(gl.FRAMEBUFFER, add('Framebuffer'));
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, target, shadow, 0);
    gl.drawBuffers([gl.NONE]);
    gl.readBuffer(gl.NONE);
    if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) throw new Error('No shadow buffer');
    gl.enable(gl.DEPTH_TEST);
    gl.enable(gl.CULL_FACE);
    gl.useProgram(lightPass);
    gl.uniformMatrix3fv(gl.getUniformLocation(lightPass,'basis'), false, lamp.basis);
    gl.viewport(0, 0, size, size);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    drawPart();
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.useProgram(scene);
    gl.clearColor(248/255,249/255,247/255,1);
    gl.uniformMatrix3fv(uniform('lamp'), false, lamp.basis);
    return {
      dispose,
      draw(width, height, yaw, tilt, zoom) {
        const scale = Math.min(width/82, height/73) * zoom;
        const view = camera(yaw, tilt, scale/width, scale/height);
        gl.viewport(0, 0, width, height);
        gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
        gl.uniformMatrix3fv(basis, false, view.basis);
        gl.uniform3fv(eye, view.eye);
        if (tilt > 0) {
          gl.uniform1i(ground, 1);
          gl.bindVertexArray(floor);
          gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
        }
        gl.uniform1i(ground, 0);
        drawPart();
      }
    };
  } catch (error) {
    dispose();
    throw error;
  }
}

export async function mount(canvas, url) {
  const response = await fetch(url, { mode: 'same-origin' });
  if (!response.ok) throw new Error('Model unavailable');
  const mesh = readBlock(await response.arrayBuffer());
  const gl = canvas.getContext('webgl2', { antialias: true, alpha: false });
  if (!gl) throw new Error('WebGL 2 is unavailable');
  let scene = renderer(gl, mesh);
  let yaw, tilt, scale, frame = 0, disposed = false;
  function draw() {
    frame = 0;
    const w = canvas.clientWidth, h = canvas.clientHeight;
    if (!w || !h || !scene || disposed) return;
    const dpr = Math.min(devicePixelRatio || 1, 2, 2560/Math.max(w,h), Math.sqrt(3600000/(w*h)));
    const width = Math.round(w*dpr), height = Math.round(h*dpr);
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width; canvas.height = height;
    }
    scene.draw(width,height,yaw,tilt,scale);
  }
  function update() {
    if (!disposed && !frame) frame = requestAnimationFrame(draw);
  }
  function reset() {
    yaw = 26*rad; tilt = 22*rad; scale = 1;
    update();
  }
  function zoom(factor) {
    if (!Number.isFinite(factor) || factor <= 0) return;
    scale = clamp(scale*factor,.5,3.5);
    update();
  }
  function turn(dx,dy) {
    yaw -= dx;
    tilt = clamp(tilt+dy,-Math.PI/2,Math.PI/2);
    update();
  }
  const pointers = new Map();
  const controller = new AbortController();
  const on = (type, fn) => canvas.addEventListener(type, fn, { signal: controller.signal, passive: false });
  const oldStyle = [canvas.style.touchAction, canvas.style.cursor];
  const oldTab = canvas.getAttribute('tabindex');
  if (canvas.tabIndex < 0) canvas.tabIndex = 0;
  canvas.style.touchAction = 'none';
  canvas.style.cursor = 'grab';
  on('pointerdown', e => {
    if (e.button !== 0 || pointers.size >= 2) return;
    canvas.focus({ preventScroll: true });
    canvas.setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, e);
    canvas.style.cursor = 'grabbing';
  });
  function release(e) {
    pointers.delete(e.pointerId);
    if (!pointers.size) canvas.style.cursor = 'grab';
  }
  for (const type of ['pointerup','pointercancel','lostpointercapture']) on(type,release);
  on('pointermove', e => {
    const prev = pointers.get(e.pointerId);
    if (!prev) return;
    pointers.set(e.pointerId,e);
    if (pointers.size === 2) {
      const other = Array.from(pointers.values()).find(p => p.pointerId !== e.pointerId);
      const gap = p => Math.max(4,Math.hypot(p.clientX-other.clientX,p.clientY-other.clientY));
      zoom(gap(e)/gap(prev));
    } else {
      const speed = Math.PI / Math.max(300, Math.min(canvas.clientWidth, canvas.clientHeight));
      turn((e.clientX-prev.clientX)*speed, (e.clientY-prev.clientY)*speed);
    }
  });
  on('wheel', e => {
    e.preventDefault();
    zoom(Math.exp(clamp(-e.deltaY*(e.deltaMode ? .045 : .0016),-.28,.28)));
  });
  on('dblclick', reset);
  on('keydown', e => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    switch (e.key) {
      case 'ArrowLeft': turn(-10*rad,0); break;
      case 'ArrowRight': turn(10*rad,0); break;
      case 'ArrowUp': turn(0,-10*rad); break;
      case 'ArrowDown': turn(0,10*rad); break;
      case '+': case '=': zoom(1.16); break;
      case '-': case '_': zoom(1/1.16); break;
      case '0': case 'Home': reset(); break;
      default: return;
    }
    e.preventDefault();
  });
  on('webglcontextlost', e => { e.preventDefault(); scene = null; });
  on('webglcontextrestored', () => { scene = renderer(gl,mesh); update(); });
  const observer = new ResizeObserver(update);
  observer.observe(canvas);
  reset();
  return {
    reset, zoom,
    destroy() {
      disposed = true;
      observer.disconnect();
      cancelAnimationFrame(frame);
      controller.abort();
      for (const id of pointers.keys()) if (canvas.hasPointerCapture(id)) canvas.releasePointerCapture(id);
      pointers.clear();
      [canvas.style.touchAction, canvas.style.cursor] = oldStyle;
      if (oldTab === null) canvas.removeAttribute('tabindex');
      else canvas.setAttribute('tabindex',oldTab);
      scene?.dispose();
      scene = null;
    }
  };
}
