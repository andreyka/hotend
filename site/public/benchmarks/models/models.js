// The gallery fetches only the selected design. STEP coordinates remain
// untouched in the downloads. Display meshes share an orbit center per model.
'use strict';
const byId = id => document.getElementById(id);
const links = [...document.querySelectorAll('#library a[data-result]')];
const canvas = byId('view');
const notice = byId('notice');
const select = byId('switch');
const isolate = byId('isolate');
let draw = () => {};
let yaw, pitch, zoom, drag;
function preset(a = .57, b = .64) {
  yaw = a;
  pitch = b;
  zoom = 1;
  draw();
}

function setup(gl) {
  const program = gl.createProgram();
  function shader(type, source) {
    const s = gl.createShader(type);
    gl.shaderSource(s, source);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(s));
    gl.attachShader(program, s);
  }
  shader(gl.VERTEX_SHADER, `#version 300 es
    layout(location=0) in vec3 p;
    uniform vec2 angle;
    uniform vec3 scale;
    out vec3 pos;
    void main() {
      vec2 c = cos(angle), s = sin(angle);
      float y = p.x*s.x+p.y*c.x;
      pos = vec3(p.x*c.x-p.y*s.x, y*s.y+p.z*c.y, y*c.y-p.z*s.y);
      gl_Position = vec4(pos*scale, 1.);
    }`);
  shader(gl.FRAGMENT_SHADER, `#version 300 es
    precision highp float;
    in vec3 pos;
    uniform vec3 base;
    out vec4 pixel;
    void main() {
      vec3 n = -normalize(cross(dFdx(pos),dFdy(pos)));
      vec3 key = normalize(vec3(-.53,.87,-.69));
      vec3 fill = normalize(vec3(.95,.3,.2));
      float light = .45 + .70*max(0.,dot(n,key)) + .31*max(0.,dot(n,fill));
      float shine = .21*pow(max(0.,dot(n,normalize(key+vec3(0,0,-1)))),22.);
      float rim = .19*pow(clamp(1.+n.z,0.,1.),3.);
      pixel = vec4(base*light + vec3(shine + rim), 1.);
    }`);
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(program));
  gl.useProgram(program);
  const uniforms = ['angle','scale','base'].map(k => gl.getUniformLocation(program,k));
  const colors = [[.29,.55,.72],[.91,.49,.19],[.36,.68,.59],[.55,.47,.81]];
  const buffer = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
  gl.enable(gl.DEPTH_TEST);

  return (model, data) => {
    const bodies = model.solid_triangles;
    if (bodies.reduce((a,b) => a+b,0)*36 !== data.byteLength) throw Error('Incomplete display mesh');
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(data), gl.STATIC_DRAW);
    const [x,y,z] = model.bounds_mm;
    draw = () => {
      const pixel = Math.min(2,window.devicePixelRatio || 1);
      const w = Math.round(canvas.clientWidth*pixel), h = Math.round(canvas.clientHeight*pixel);
      if (!w || !h) return;
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
      }
      const c = Math.abs(Math.cos(yaw)), s = Math.abs(Math.sin(yaw));
      const width = x*c+y*s;
      const height = (x*s+y*c)*Math.abs(Math.sin(pitch))+z*Math.abs(Math.cos(pitch));
      const fit = 1.55*zoom*Math.min(w/width,h/height);
      gl.viewport(0,0,w,h);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      gl.uniform2f(uniforms[0],yaw,pitch);
      gl.uniform3f(uniforms[1],fit/w,fit/h,1/Math.hypot(x,y,z));
      let offset = 0;
      bodies.forEach((n,i) => {
        if (!isolate.value || +isolate.value === i+1) {
          gl.uniform3fv(uniforms[2],colors[i%colors.length]);
          gl.drawArrays(gl.TRIANGLES,offset,3*n);
        }
        offset += 3*n;
      });
    };
    preset();
  };
}

function controls() {
  const magnify = factor => {zoom = Math.min(5,Math.max(.5,zoom*factor));draw()};
  byId('reset').onclick = () => {isolate.value = '';preset()};
  byId('front').onclick = () => preset(0,0);
  byId('top').onclick = () => preset(0,Math.PI/2);
  byId('side').onclick = () => preset(Math.PI/2,0);
  byId('in').onclick = () => magnify(1.16);
  byId('out').onclick = () => magnify(1/1.16);
  isolate.onchange = () => draw();
  canvas.onpointerdown = e => {
    drag = [e.clientX,e.clientY];
    canvas.setPointerCapture(e.pointerId);
  };
  canvas.onpointermove = e => {
    if (!drag) return;
    yaw += (e.clientX-drag[0])*.012;
    pitch += (e.clientY-drag[1])*.012;
    drag = [e.clientX,e.clientY];
    draw();
  };
  canvas.onlostpointercapture = canvas.onpointerup = canvas.onpointercancel = () => {drag=null};
  canvas.onwheel = e => { e.preventDefault();magnify(Math.exp(-e.deltaY*.001)) };
  canvas.onkeydown = e => {
    switch(e.key) {
      case 'ArrowLeft': yaw-=.1;break;
      case 'ArrowRight': yaw+=.1;break;
      case 'ArrowUp': pitch+=.1;break;
      case 'ArrowDown': pitch-=.1;break;
      case '+': case '=': magnify(1.16);break;
      case '-': magnify(1/1.16);break;
      default: return;
    }
    e.preventDefault();
    draw();
  };
  new ResizeObserver(() => draw()).observe(canvas);
}

async function start() {
  if (!links.length) return;
  const response = await fetch('../latest-step/index.json');
  if (!response.ok) return;
  const list = await response.json();
  const models = new Map(list.map(m => ['#'+m.suite+'/'+m.id,m]));
  for (const section of byId('library').querySelectorAll('section')) {
    const group = document.createElement('optgroup');
    group.label = section.querySelector('h2').textContent;
    for (const link of section.querySelectorAll('a[data-result]')) {
      group.append(new Option(link.querySelector('span').textContent,link.hash));
    }
    select.append(group);
  }
  select.onchange = () => { location.hash = select.value };
  const gl = canvas.getContext('webgl2',{antialias:true,alpha:true});
  let show;
  if (gl) {
    try { show = setup(gl); controls(); } catch { show = undefined }
  }
  let loading;
  async function choose() {
    const link = links.find(a => a.hash === location.hash) || links[0];
    const model = models.get(link.hash);
    if (!model) return;
    byId('inspector').hidden = false;
    for (const a of links) {
      if (a === link) a.setAttribute('aria-current','true');
      else a.removeAttribute('aria-current');
    }
    const name = link.querySelector('span').textContent;
    const local = model.suite === 'internal';
    select.value = link.hash;
    byId('title').textContent = name;
    document.title = name + ' · Hotend 0.1.2';
    byId('result').textContent = link.dataset.result + ' ↗';
    byId('result').href = '../#' + (local ? 'workflow-' : 'cad-') + model.id;
    byId('download').href = link.nextElementSibling.href;
    byId('size').textContent = model.bounds_mm.map(v=>+v.toFixed(3)).join(' × ');
    byId('volume').textContent = model.volume_mm3.toLocaleString('en-US',{maximumFractionDigits:2});
    byId('count').textContent = model.solid_triangles.length;
    isolate.replaceChildren(new Option('All solids',''));
    model.solid_triangles.forEach((_,i) => isolate.append(new Option('Solid '+(i+1),i+1)));
    isolate.hidden = model.solid_triangles.length < 2;
    if (!show) {
      notice.textContent = 'WebGL 2 unavailable. You can still download the STEP file.';
      return;
    }
    loading?.abort();
    loading = new AbortController();
    const signal = loading.signal;
    draw = () => {};
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    notice.textContent = 'Loading model…';
    try {
      const res = await fetch('../latest-step/'+link.hash.slice(1)+'.bin',{signal});
      if (!res.ok) throw Error('Mesh unavailable');
      const data = await res.arrayBuffer();
      if (signal.aborted) return;
      show(model,data);
      notice.textContent = '';
    } catch {
      if (!signal.aborted) notice.textContent = 'Preview unavailable. Download the STEP file to inspect this design.';
    }
  }
  window.addEventListener('hashchange', choose);
  await choose();
  const library = byId('library');
  const current = library.querySelector('[aria-current]');
  if (current && library.clientHeight) {
    library.scrollTop = current.getBoundingClientRect().top - library.getBoundingClientRect().top - library.clientHeight/2;
  }
}
start();
