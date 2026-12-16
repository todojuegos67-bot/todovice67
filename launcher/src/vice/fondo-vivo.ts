// Fondo vivo de TodoVice 67: la imagen NO se mueve; se animan efectos encima, en la GPU (WebGL), a la frecuencia del monitor.
// Máscaras (mascaras.png): R = agua (abajo) y pelo de ella (arriba, uv.y < 0.6), G = palmeras, B = letras del logo, A = cielo.
const VS = `attribute vec2 p; varying vec2 v; void main(){ v = p*0.5+0.5; v.y = 1.0-v.y; gl_Position = vec4(p,0.,1.); }`
const FS = `precision highp float;
varying vec2 v; uniform sampler2D img, msk; uniform float t; uniform vec2 esc, des;
float h(vec2 p){ return fract(sin(dot(p, vec2(127.1,311.7)))*43758.5453); }
float n(vec2 p){ vec2 i=floor(p), f=fract(p); f=f*f*(3.-2.*f);
  return mix(mix(h(i),h(i+vec2(1,0)),f.x), mix(h(i+vec2(0,1)),h(i+1.),f.x), f.y); }
void main(){
  vec2 uv = v*esc + des;                       // recorte tipo "cover", fijo
  vec4 m = texture2D(msk, uv);
  // Palmeras (grande de la izquierda, las dos pequeñas del logo y la grande de la derecha): cada una
  // gira un poco alrededor de su copa con rachas de viento; la máscara G pesa 0 en troncos y copa y
  // sube hacia las puntas de las hojas, así que solo se mueven las hojas.
  if (m.g > 0.004) {
    vec2 c0 = vec2(0.092, 0.083), c1 = vec2(0.154, 0.152), c2 = vec2(0.346, 0.193), c3 = vec2(0.9375, 0.185);
    vec2 asp = vec2(1.7778, 1.);
    float d0 = length((uv-c0)*asp), d1 = length((uv-c1)*asp), d2 = length((uv-c2)*asp), d3 = length((uv-c3)*asp);
    vec2 copa = c0; float fase = 0.;
    if (d1 < d0) { copa = c1; fase = 1.7; d0 = d1; }
    if (d2 < d0) { copa = c2; fase = 3.1; d0 = d2; }
    if (d3 < d0) { copa = c3; fase = 4.6; }
    vec2 d = (uv - copa) * asp;
    float viento = 0.62 + 0.38 * (0.5 + 0.5*sin(t*0.21)) * (0.5 + 0.5*sin(t*0.13 + 1.7));
    float ang = (sin(t*0.78 + fase) * 0.62 + sin(t*1.61 + 1.1 + fase) * 0.26 + sin(t*2.9 + 0.4 + fase*1.3) * 0.12) * 0.035 * viento;
    vec2 giro = vec2(-d.y, d.x) * ang;
    vec2 temblor = vec2(sin(t*3.6 + uv.y*38. + uv.x*21.) + 0.5*sin(t*6.1 + uv.y*71.), cos(t*3.1 + uv.x*33.) + 0.5*cos(t*5.3 + uv.x*64.)) * 0.0012 * viento;
    uv -= (vec2(giro.x / 1.7778, giro.y) + temblor) * m.g;
  }
  // R arriba es el pelo de ella (uv.y < 0.46); abajo, el agua (uv.y > 0.72).
  float pelo = m.r * (1. - step(0.6, uv.y)), agua = m.r - pelo;
  // Pelo: la coleta se mece con la brisa; ondas que bajan por los mechones, más en las puntas
  // (la máscara ya pesa más lejos de la raíz), con rachas lentas.
  if (pelo > 0.004) {
    float racha = 0.7 + 0.3 * sin(t*0.37) * sin(t*0.23 + 1.3);
    float ondas = sin(t*1.25 - uv.y*38.) * 0.55 + sin(t*2.05 - uv.y*71. + uv.x*29.) * 0.3 + sin(t*3.4 - uv.y*120.) * 0.15;
    uv.x += ondas * 0.0021 * racha * pelo;
    uv.y += (sin(t*1.7 - uv.x*55.) * 0.0007) * racha * pelo;
  }
  // Agua: ondulación del reflejo.
  uv.x += (sin(uv.y*820. - t*2.2)*0.0009 + sin(uv.y*210. + t*1.4)*0.0007) * agua;
  uv.y += sin(uv.x*95. + t*1.6)*0.00035 * agua;
  // Un poco hacia el detalle fino (la imagen es 4K y se reduce a la ventana).
  vec3 c = texture2D(img, uv, -0.6).rgb;
  // Destellos del sol sobre el agua.
  float s = n(uv*vec2(260.,1500.) + vec2(t*0.9, 0.)) * n(uv*vec2(90.,500.) - vec2(t*0.35, 0.));
  c += pow(max(s-0.42, 0.)*2.6, 3.) * vec3(1.,.9,.78) * 2.2 * agua;
  // Sol: resplandor que late y rayos de luz que giran despacio.
  vec2 sol = vec2(0.258, 0.20); vec2 d = (uv - sol) * vec2(1.78, 1.);
  float r = length(d), a = atan(d.y, d.x);
  c += vec3(1.,.72,.48) * exp(-r*r*140.) * (0.05 + 0.03*sin(t*1.4)) * m.a;
  float rayos = pow(abs(sin(a*9. + t*0.12)), 14.) + 0.6*pow(abs(sin(a*5. - t*0.08 + 1.)), 18.);
  c += vec3(1.,.78,.6) * rayos * exp(-r*4.5) * 0.035 * m.a;
  // Estrella fugaz: cada 9 s, en un sitio distinto del cielo, una línea de luz cruza y se apaga.
  {
    float ciclo = floor(t/9.), ft = fract(t/9.);
    vec2 ini = vec2(0.35 + 0.5*h(vec2(ciclo, 1.)), 0.04 + 0.16*h(vec2(ciclo, 2.)));
    vec2 dir = normalize(vec2(-1., 0.38 + 0.2*h(vec2(ciclo, 3.))));
    float viva = smoothstep(0., 0.02, ft) * (1. - smoothstep(0.06, 0.11, ft));
    vec2 cabeza = ini + dir * ft * 2.6;
    vec2 e = (uv - cabeza) * vec2(1.7778, 1.);
    vec2 ed = dir * vec2(1.7778, 1.); ed = normalize(ed);
    float a1 = dot(e, ed), b1 = abs(dot(e, vec2(-ed.y, ed.x)));
    float cola = exp(-b1*b1*90000.) * smoothstep(-0.16, 0., a1) * (1. - step(0., a1)) * (1. + a1/0.16);
    c += vec3(1.,.92,.85) * (cola * 1.4 + exp(-dot(e,e)*40000.) * 2.) * viva * m.a;
  }
  // Logo: (1) barrido de luz con borde de color, cada 4,5 s; (2) respiración de neón (rosa-cian);
  // (3) destellos en forma de estrella que aparecen y se apagan sobre las letras. Solo en las letras (m.b).
  if (m.b > 0.003) {
    // Solo la cara de las letras (lo claro), no el contorno oscuro ni la sombra de debajo.
    float cara = smoothstep(0.38, 0.72, dot(c, vec3(0.3, 0.59, 0.11))) * m.b;
    float diag = uv.x + uv.y*0.45, fase = fract(t/4.5), pos = fase*1.1 - 0.05;
    float banda = exp(-pow((diag - pos)/0.022, 2.)), nucleo = exp(-pow((diag - pos)/0.006, 2.));
    vec3 tinte = mix(vec3(1.,.55,.9), vec3(.55,.95,1.), smoothstep(-0.02, 0.02, diag - pos));
    c += (banda * 0.45 * tinte + nucleo * 0.55) * cara;
    vec3 neon = mix(vec3(1.,.25,.75), vec3(.2,.9,1.), 0.5 + 0.5*sin(t*0.9));
    // Parpadeo de tubo de neón de vez en cuando (aleatorio, breve), como un letrero real.
    float tubo = 1. - 0.55 * step(0.93, h(vec2(floor(t*9.), 7.))) * step(0.6, h(vec2(floor(t/5.), 3.)));
    c += neon * cara * (0.05 + 0.04*sin(t*2.2)) * tubo;
    // Nitidez de las letras: contraste fino (máscara de enfoque) solo en el logo.
    vec2 px = vec2(1./3840., 1./2160.) * 1.6;
    vec3 alrededor = (texture2D(img, uv + vec2(px.x, 0.), -0.6).rgb + texture2D(img, uv - vec2(px.x, 0.), -0.6).rgb
                    + texture2D(img, uv + vec2(0., px.y), -0.6).rgb + texture2D(img, uv - vec2(0., px.y), -0.6).rgb) * 0.25;
    c += (c - alrededor) * 1.1 * m.b;
    // Contorno de neón: el borde oscuro de las letras se enciende con luz rosa-cian que late.
    float l = dot(c, vec3(0.3, 0.59, 0.11));
    float borde = m.b * (1. - smoothstep(0.18, 0.42, l));
    c += neon * borde * (0.45 + 0.25*sin(t*2.2)) * tubo;
    vec2 celda = floor(uv * vec2(46., 26.)), dentro = fract(uv * vec2(46., 26.)) - 0.5;
    float azar = h(celda), vida = fract(t*0.35 + azar*7.);
    float brillo = step(0.86, azar) * pow(sin(vida*3.14159), 6.);
    vec2 q = dentro * vec2(46./26., 1.) * 2.4;
    float estrella = exp(-abs(q.x)*14.) * exp(-abs(q.y)*2.2) + exp(-abs(q.y)*14.) * exp(-abs(q.x)*2.2);
    c += vec3(1.,.96,.88) * estrella * brillo * 1.2 * cara;
  }
  // Halo de neón alrededor del logo (fuera de las letras): la máscara difuminada en 8 direcciones.
  if (uv.x < 0.6 && uv.y < 0.5) {
    float halo = 0.;
    for (int i = 0; i < 8; i++) {
      float an = float(i) * 0.7854;
      halo += texture2D(msk, uv + vec2(cos(an)/1.7778, sin(an)) * 0.011).b;
    }
    halo = max(halo / 8. - m.b, 0.);
    vec3 neon2 = mix(vec3(1.,.25,.75), vec3(.2,.9,1.), 0.5 + 0.5*sin(t*0.9 + uv.x*6.));
    float tubo2 = 1. - 0.55 * step(0.93, h(vec2(floor(t*9.), 7.))) * step(0.6, h(vec2(floor(t/5.), 3.)));
    c += neon2 * halo * (0.55 + 0.2*sin(t*2.2)) * tubo2;
  }
  gl_FragColor = vec4(c, 1.);
}`

function cargar(src: string): Promise<HTMLImageElement> {
  return new Promise((ok, mal) => { const i = new Image(); i.onload = () => ok(i); i.onerror = mal; i.src = src })
}

export async function fondoVivo(lienzo: HTMLCanvasElement, fondo: string, mascaras: string): Promise<boolean> {
  const gl = (lienzo.getContext('webgl2', { antialias: false, alpha: false, powerPreference: 'high-performance' })
    ?? lienzo.getContext('webgl', { antialias: false, alpha: false, powerPreference: 'high-performance' })) as WebGLRenderingContext | null
  if (!gl) return false
  const gl2 = typeof WebGL2RenderingContext !== 'undefined' && gl instanceof WebGL2RenderingContext
  const [img, msk] = await Promise.all([cargar(fondo), cargar(mascaras)])
  const sh = (tipo: number, src: string) => { const s = gl.createShader(tipo)!; gl.shaderSource(s, src); gl.compileShader(s); return s }
  const prog = gl.createProgram()!
  gl.attachShader(prog, sh(gl.VERTEX_SHADER, VS)); gl.attachShader(prog, sh(gl.FRAGMENT_SHADER, FS)); gl.linkProgram(prog)
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) return false
  gl.useProgram(prog)
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer())
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW)
  const p = gl.getAttribLocation(prog, 'p'); gl.enableVertexAttribArray(p); gl.vertexAttribPointer(p, 2, gl.FLOAT, false, 0, 0)
  const tex = (unidad: number, im: HTMLImageElement, nombre: string) => {
    gl.activeTexture(gl.TEXTURE0 + unidad); gl.bindTexture(gl.TEXTURE_2D, gl.createTexture())
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, im)
    // Mipmaps (WebGL2): la imagen 4K se reduce a la ventana sin dientes ni brillo raro, nítida.
    const mips = gl2 && nombre === 'img'
    if (mips) gl.generateMipmap(gl.TEXTURE_2D)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, mips ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE)
    gl.uniform1i(gl.getUniformLocation(prog, nombre), unidad)
  }
  tex(0, img, 'img'); tex(1, msk, 'msk')
  const uT = gl.getUniformLocation(prog, 't'), uE = gl.getUniformLocation(prog, 'esc'), uD = gl.getUniformLocation(prog, 'des')
  const ajustar = () => {
    const dpr = window.devicePixelRatio || 1
    const w = Math.round(lienzo.clientWidth * dpr), h = Math.round(lienzo.clientHeight * dpr)
    if (lienzo.width !== w || lienzo.height !== h) { lienzo.width = w; lienzo.height = h }
    gl.viewport(0, 0, w, h)
    // "cover" anclado al 30 % / 40 %: la imagen llena la ventana sin deformarse y no se mueve.
    const ri = img.width / img.height, rv = w / h
    const ex = rv > ri ? 1 : rv / ri, ey = rv > ri ? ri / rv : 1
    gl.uniform2f(uE, ex, ey); gl.uniform2f(uD, (1 - ex) * 0.3, (1 - ey) * 0.4)
  }
  const t0 = performance.now()
  const fotograma = (ahora: number) => {
    if (!document.hidden) { ajustar(); gl.uniform1f(uT, (ahora - t0) / 1000); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4) }
    requestAnimationFrame(fotograma)
  }
  requestAnimationFrame(fotograma)
  return true
}

// Reloj de arena animado (la arena cae y el reloj se da la vuelta), dibujado a la frecuencia del monitor.
export function relojDeArena(lienzo: HTMLCanvasElement): () => void {
  const ctx = lienzo.getContext('2d')!
  const dpr = Math.min(window.devicePixelRatio || 1, 2)
  const W = 34, H = 50
  lienzo.width = W * dpr; lienzo.height = H * dpr; lienzo.style.width = W + 'px'; lienzo.style.height = H + 'px'
  let vivo = true
  const ciclo = 3.2, giro = 0.55
  const t0 = performance.now()
  const dibujar = (ahora: number) => {
    if (!vivo) return
    const t = (ahora - t0) / 1000, f = t % (ciclo + giro)
    const caida = Math.min(f / ciclo, 1), girando = f > ciclo ? (f - ciclo) / giro : 0
    const ease = girando < 0.5 ? 2 * girando * girando : 1 - Math.pow(-2 * girando + 2, 2) / 2
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0); ctx.clearRect(0, 0, W, H)
    ctx.translate(W / 2, H / 2); ctx.rotate(Math.PI * ease); ctx.translate(-W / 2, -H / 2)
    const oro = ctx.createLinearGradient(0, 0, W, 0); oro.addColorStop(0, '#ffd36b'); oro.addColorStop(1, '#ff9a3c')
    const arena = ctx.createLinearGradient(0, 0, 0, H); arena.addColorStop(0, '#ff7ac6'); arena.addColorStop(1, '#ff3fa4')
    // Vidrio.
    ctx.beginPath(); ctx.moveTo(7, 5); ctx.lineTo(27, 5); ctx.quadraticCurveTo(27, 18, 18.5, 25); ctx.quadraticCurveTo(27, 32, 27, 45)
    ctx.lineTo(7, 45); ctx.quadraticCurveTo(7, 32, 15.5, 25); ctx.quadraticCurveTo(7, 18, 7, 5); ctx.closePath()
    ctx.fillStyle = 'rgba(255,255,255,.08)'; ctx.fill()
    ctx.save(); ctx.clip()
    ctx.fillStyle = arena
    const arriba = 1 - caida
    ctx.fillRect(0, 25 - 18 * arriba, W, 18 * arriba)                      // arena de arriba que baja
    ctx.beginPath(); const alto = 3 + 15 * caida                           // montón de abajo que crece
    ctx.moveTo(6, 45); ctx.lineTo(28, 45); ctx.lineTo(28, 45 - alto * 0.55); ctx.quadraticCurveTo(17, 45 - alto * 1.3, 6, 45 - alto * 0.55); ctx.fill()
    if (caida < 1 && !girando) {                                           // hilo de arena con granos
      ctx.fillRect(16.4, 24, 1.2, 21 - alto * 0.9)
      for (let i = 0; i < 4; i++) { const y = 26 + ((t * 40 + i * 5) % (18 - alto * 0.6)); ctx.fillRect(16.2 + (i % 2) * 0.8, y, 1.2, 1.2) }
    }
    ctx.restore()
    ctx.strokeStyle = 'rgba(255,230,180,.9)'; ctx.lineWidth = 1.4; ctx.stroke()
    ctx.fillStyle = oro; ctx.fillRect(3, 2, 28, 3.5); ctx.fillRect(3, 44.5, 28, 3.5)
    requestAnimationFrame(dibujar)
  }
  requestAnimationFrame(dibujar)
  return () => { vivo = false }
}
