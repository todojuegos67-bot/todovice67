// Fondo vivo de TodoVice 67: la imagen NO se mueve; se animan efectos encima, en la GPU (WebGL), a la frecuencia del monitor.
// mascaras.png:  R = agua (abajo, uv.y > 0.6) y pelo de ella (arriba; pesa 0 en la goma de la coleta y 1 en las puntas),
//                G = palmeras (0 en troncos y copas, 1 en las puntas; las pequeñas del skyline con poco peso), B = letras del logo, A = cielo.
// mascaras2.png: R = edificios (ventanas), G = coche (brillo), B = espuma de la orilla, A = pájaros y yate (manchas suaves).
const VS = `attribute vec2 p; varying vec2 v; void main(){ v = p*0.5+0.5; v.y = 1.0-v.y; gl_Position = vec4(p,0.,1.); }`
const FS = `precision highp float;
varying vec2 v; uniform sampler2D img, msk, msk2; uniform float t; uniform vec2 esc, des;
const vec2 ASP = vec2(1.7778, 1.);
float h(vec2 p){ return fract(sin(dot(p, vec2(127.1,311.7)))*43758.5453); }
float n(vec2 p){ vec2 i=floor(p), f=fract(p); f=f*f*(3.-2.*f);
  return mix(mix(h(i),h(i+vec2(1,0)),f.x), mix(h(i+vec2(0,1)),h(i+1.),f.x), f.y); }
vec2 perp(vec2 d){ return vec2(-d.y, d.x); }
void main(){
  vec2 uv = v*esc + des;                       // recorte tipo "cover", fijo
  vec4 m = texture2D(msk, uv), m2 = texture2D(msk2, uv);
  float racha = 0.55 + 0.45*smoothstep(0.25, 0.85, n(vec2(t*0.11, 3.7)));   // rachas de viento lentas, compartidas
  // Pájaros y yate: su mancha (m2.a) se desplaza entera; el cielo/agua de alrededor es liso y no se nota.
  if (m2.a > 0.003) {
    vec2 c0 = vec2(0.4542,0.4407), c1 = vec2(0.5156,0.4741), c2 = vec2(0.5198,0.5407), c3 = vec2(0.1615,0.7333);
    float d0 = length((uv-c0)*ASP), d1 = length((uv-c1)*ASP), d2 = length((uv-c2)*ASP), d3 = length((uv-c3)*ASP);
    vec2 cc = c0; float f = 0.; if (d1 < d0) { cc = c1; f = 2.1; d0 = d1; } if (d2 < d0) { cc = c2; f = 4.3; d0 = d2; }
    vec2 w;
    if (d3 < d0) {                                // yate: sube y baja y se balancea un poco
      w = vec2(0., sin(t*1.1)*0.0011 + (uv.x - c3.x)*sin(t*0.83 + 0.5)*0.012);
    } else {                                      // pájaro: planea en un ocho pequeño, cabecea y aletea (se estira en vertical)
      vec2 off = vec2(sin(t*0.21 + f)*0.0045, sin(t*0.42 + f)*0.0022 + sin(t*0.9 + f)*0.0008);
      float alas = 1. + 0.16*sin(t*2.6 + f)*smoothstep(0.3, 0.8, sin(t*0.37 + f*1.7));
      vec2 q = uv - cc - off; q.y /= alas;
      w = uv - (cc + q);
    }
    uv -= w * m2.a;
  }
  // Palmeras: las grandes giran un poco alrededor de su copa; cada hoja con su fase (según su ángulo) y rachas.
  if (m.g > 0.004) {
    if (uv.y > 0.6) {                             // palmeritas del fondo, muy suave
      uv.x -= (sin(t*1.2 + uv.x*90.) * 0.6 + sin(t*2.3 + uv.x*170.) * 0.4) * 0.0012 * racha * m.g;
    } else {
      vec2 c0 = vec2(0.0885,0.0741), c1 = vec2(0.1542,0.1574), c2 = vec2(0.349,0.2), c3 = vec2(0.9323,0.213);
      float d0 = length((uv-c0)*ASP), d1 = length((uv-c1)*ASP), d2 = length((uv-c2)*ASP), d3 = length((uv-c3)*ASP);
      vec2 copa = c0; float fase = 0.;
      if (d1 < d0) { copa = c1; fase = 1.7; d0 = d1; } if (d2 < d0) { copa = c2; fase = 3.1; d0 = d2; } if (d3 < d0) { copa = c3; fase = 4.6; }
      vec2 d = (uv - copa) * ASP;
      float hoja = atan(d.y, d.x) * 3.;           // fase por hoja (continua alrededor de la copa)
      float ang = (sin(t*0.78 + fase) * 0.55 + sin(t*1.61 + 1.1 + fase + hoja*0.5) * 0.3 + sin(t*2.9 + 0.4 + hoja) * 0.15) * 0.034 * racha;
      vec2 giro = perp(d) * ang;
      float l = length(d);
      vec2 temblor = perp(normalize(d + 1e-5)) * (sin(t*4.1 + l*90. + hoja) * 0.0009 + sin(t*6.7 + l*160.) * 0.0004) * racha;
      uv -= (vec2(giro.x / ASP.x, giro.y) + temblor) * m.g;
    }
  }
  float pelo = m.r * (1. - step(0.6, uv.y)), agua = m.r - pelo;
  // Pelo: la coleta se mece entera desde la goma (0.622, 0.243) y las puntas rizadas llevan su propio vaivén.
  if (pelo > 0.004) {
    vec2 d = (uv - vec2(0.6219, 0.2426)) * ASP;
    float l = length(d);
    float a = (sin(t*0.85) * 0.6 + sin(t*1.55 + 1.) * 0.28 + sin(t*2.7 + 2.) * 0.12) * 0.03 * racha;
    vec2 g = perp(d) * a;
    vec2 sec = perp(normalize(d + 1e-5)) * (sin(t*2.1 - l*45.) * 0.0016 + sin(t*3.3 - l*80. + 1.3) * 0.0007) * racha * pelo;
    uv -= (vec2(g.x / ASP.x, g.y) + sec) * pelo;
  }
  // Agua: ondas suaves del reflejo.
  if (agua > 0.003) {
    uv.x += (sin(uv.y*900. - t*2.0)*0.0007 + sin(uv.y*260. + t*1.3)*0.0005) * agua;
    uv.y += sin(uv.x*120. + t*1.5)*0.0003 * agua;
  }
  // Nubes: el cielo deriva despacio a un lado y a otro (el sol no se mueve).
  vec2 sol = vec2(0.26, 0.19);
  float rs = length((uv - sol) * ASP);
  float nubes = m.a * smoothstep(0.14, 0.22, rs);
  uv.x -= (sin(t*0.045) * 0.0026 + sin(t*0.11 + uv.y*9.) * 0.0006) * nubes * (1.2 - uv.y*2.);
  vec3 c = texture2D(img, uv, -0.6).rgb;
  float lum = dot(c, vec3(0.3, 0.59, 0.11));
  // Reflejos del atardecer en el mar: destellos que corren y bandas de luz que respiran.
  if (agua > 0.003) {
    float s = n(uv*vec2(300.,1800.) + vec2(t*0.8, 0.)) * n(uv*vec2(80.,600.) - vec2(t*0.3, 0.));
    c += pow(max(s-0.4, 0.)*2.6, 3.) * vec3(1.,.88,.7) * (1.2 + 2.*lum) * agua;
    float banda = sin(uv.y*1400. - t*2.6 + n(uv*vec2(40.,300.) + t*0.2)*6.);
    c *= 1. + banda * 0.035 * agua;
  }
  // Espuma de la orilla: se ilumina y se apaga como si llegara la ola (la arena no se mueve).
  float ola = 0.5 + 0.5*sin(t*0.62);
  c += vec3(1.,.96,.92) * m2.b * (0.05 + 0.16*ola*ola) * (0.6 + 0.4*n(vec2(uv.x*260. - t*0.4, t*0.3)));
  // Sol: resplandor que late y rayos de luz que giran despacio.
  vec2 ds = (uv - sol) * ASP; float r = length(ds), an = atan(ds.y, ds.x);
  c += vec3(1.,.72,.48) * exp(-r*r*140.) * (0.05 + 0.03*sin(t*1.4)) * m.a;
  float rayos = pow(abs(sin(an*9. + t*0.12)), 14.) + 0.6*pow(abs(sin(an*5. - t*0.08 + 1.)), 18.);
  c += vec3(1.,.78,.6) * rayos * exp(-r*4.5) * 0.035 * m.a;
  // Estrella fugaz: cada 9 s, en un sitio distinto del cielo.
  {
    float ciclo = floor(t/9.), ft = fract(t/9.);
    vec2 ini = vec2(0.4 + 0.45*h(vec2(ciclo, 1.)), 0.03 + 0.12*h(vec2(ciclo, 2.)));
    vec2 dir = normalize(vec2(-1., 0.38 + 0.2*h(vec2(ciclo, 3.))));
    float viva = smoothstep(0., 0.02, ft) * (1. - smoothstep(0.06, 0.11, ft));
    vec2 e = (uv - (ini + dir * ft * 2.6)) * ASP, ed = normalize(dir * ASP);
    float a1 = dot(e, ed), b1 = abs(dot(e, perp(ed)));
    float cola = exp(-b1*b1*90000.) * smoothstep(-0.16, 0., a1) * (1. - step(0., a1)) * (1. + a1/0.16);
    c += vec3(1.,.92,.85) * (cola * 1.4 + exp(-dot(e,e)*40000.) * 2.) * viva * m.a;
  }
  // Ventanas de la ciudad que se encienden y apagan despacio, al azar.
  if (m2.r > 0.05) {
    vec2 cel = floor(uv * vec2(560., 620.)), fr = fract(uv * vec2(560., 620.));
    float az = h(cel), on = step(0.982, az);
    float vent = step(0.2, fr.x) * step(fr.x, 0.75) * step(0.2, fr.y) * step(fr.y, 0.7);
    float tw = smoothstep(0.2, 1., sin(t*(0.25 + az*0.6) + az*60.));
    c += vec3(1.,.86,.58) * on * vent * tw * 0.32 * m2.r;
  }
  // Coche: de vez en cuando un brillo lento recorre el capó y los cromados.
  if (m2.g > 0.02) {
    float ft = fract(t/12.), pos = ft*2.4 - 0.4, dg = uv.x + uv.y*0.55 - 0.55;
    float brillo = exp(-pow((dg - pos)/0.018, 2.)) * smoothstep(0., 0.05, ft) * (1. - smoothstep(0.4, 0.5, ft));
    c += vec3(1.,.93,.85) * brillo * (0.12 + 0.45*lum*lum) * m2.g;
  }
  // Logo: barrido de luz, respiración de neón, destellos, nitidez y contorno; el "67" dorado late con su brillo.
  vec3 neon = mix(vec3(1.,.25,.75), vec3(.2,.9,1.), 0.5 + 0.5*sin(t*0.9));
  float tubo = 1. - 0.55 * step(0.93, h(vec2(floor(t*9.), 7.))) * step(0.6, h(vec2(floor(t/5.), 3.)));
  float oro = smoothstep(0.37, 0.39, uv.x);       // el "67" empieza en uv.x ≈ 0.38
  if (m.b > 0.003) {
    float cara = smoothstep(0.38, 0.72, lum) * m.b;
    float diag = uv.x + uv.y*0.45, fase = fract(t/4.5), pos = fase*1.1 - 0.05;
    float banda = exp(-pow((diag - pos)/0.022, 2.)), nucleo = exp(-pow((diag - pos)/0.006, 2.));
    vec3 tinte = mix(vec3(1.,.55,.9), vec3(.55,.95,1.), smoothstep(-0.02, 0.02, diag - pos));
    c += (banda * 0.45 * tinte + nucleo * 0.55) * cara;
    c += neon * cara * (0.05 + 0.04*sin(t*2.2)) * tubo * (1. - oro);
    c += vec3(1.,.78,.3) * cara * oro * (0.05 + 0.07*(0.5 + 0.5*sin(t*1.6)));
    vec2 px = vec2(1./3840., 1./2160.) * 1.6;
    vec3 alr = (texture2D(img, uv + vec2(px.x, 0.), -0.6).rgb + texture2D(img, uv - vec2(px.x, 0.), -0.6).rgb
              + texture2D(img, uv + vec2(0., px.y), -0.6).rgb + texture2D(img, uv - vec2(0., px.y), -0.6).rgb) * 0.25;
    c += (c - alr) * 1.1 * m.b;
    float borde = m.b * (1. - smoothstep(0.18, 0.42, dot(c, vec3(0.3, 0.59, 0.11))));
    c += mix(neon, vec3(1.,.7,.25), oro) * borde * (0.45 + 0.25*sin(t*2.2)) * tubo;
    vec2 celda = floor(uv * vec2(46., 26.)), dentro = fract(uv * vec2(46., 26.)) - 0.5;
    float azar = h(celda), vida = fract(t*0.35 + azar*7.);
    float chispa = step(0.86, azar) * pow(sin(vida*3.14159), 6.);
    vec2 q = dentro * vec2(46./26., 1.) * 2.4;
    float estrella = exp(-abs(q.x)*14.) * exp(-abs(q.y)*2.2) + exp(-abs(q.y)*14.) * exp(-abs(q.x)*2.2);
    c += vec3(1.,.96,.88) * estrella * chispa * 1.2 * cara;
  }
  // Halo de neón alrededor del logo (fuera de las letras); alrededor del "67", halo dorado que late.
  if (uv.x < 0.55 && uv.y < 0.45) {
    float halo = 0.;
    for (int i = 0; i < 8; i++) {
      float a8 = float(i) * 0.7854;
      halo += texture2D(msk, uv + vec2(cos(a8)/1.7778, sin(a8)) * 0.011).b;
    }
    halo = max(halo / 8. - m.b, 0.);
    vec3 neon2 = mix(vec3(1.,.25,.75), vec3(.2,.9,1.), 0.5 + 0.5*sin(t*0.9 + uv.x*6.));
    neon2 = mix(neon2, vec3(1.,.72,.28) * (0.8 + 0.5*(0.5 + 0.5*sin(t*1.6))), oro);
    c += neon2 * halo * (0.55 + 0.2*sin(t*2.2)) * tubo;
  }
  gl_FragColor = vec4(c, 1.);
}`

function cargar(src: string): Promise<HTMLImageElement> {
  return new Promise((ok, mal) => { const i = new Image(); i.onload = () => ok(i); i.onerror = mal; i.src = src })
}

export async function fondoVivo(lienzo: HTMLCanvasElement, fondo: string, mascaras: string, mascaras2: string): Promise<boolean> {
  const gl = (lienzo.getContext('webgl2', { antialias: false, alpha: false, powerPreference: 'high-performance' })
    ?? lienzo.getContext('webgl', { antialias: false, alpha: false, powerPreference: 'high-performance' })) as WebGLRenderingContext | null
  if (!gl) return false
  const gl2 = typeof WebGL2RenderingContext !== 'undefined' && gl instanceof WebGL2RenderingContext
  const [img, msk, msk2] = await Promise.all([cargar(fondo), cargar(mascaras), cargar(mascaras2)])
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
  tex(0, img, 'img'); tex(1, msk, 'msk'); tex(2, msk2, 'msk2')
  const uT = gl.getUniformLocation(prog, 't'), uE = gl.getUniformLocation(prog, 'esc'), uD = gl.getUniformLocation(prog, 'des')
  const ajustar = () => {
    // Fondo a 0,6 de la ventana (lo escala el navegador): el lanzador no pelea con el juego por la gráfica.
    const dpr = Math.min(window.devicePixelRatio || 1, 1.5) * 0.6
    const w = Math.max(1, Math.round(lienzo.clientWidth * dpr)), h = Math.max(1, Math.round(lienzo.clientHeight * dpr))
    if (lienzo.width !== w || lienzo.height !== h) { lienzo.width = w; lienzo.height = h }
    gl.viewport(0, 0, w, h)
    // "cover" anclado al 30 % / 40 %: la imagen llena la ventana sin deformarse y no se mueve.
    const ri = img.width / img.height, rv = w / h
    const ex = rv > ri ? 1 : rv / ri, ey = rv > ri ? ri / rv : 1
    gl.uniform2f(uE, ex, ey); gl.uniform2f(uD, (1 - ex) * 0.3, (1 - ey) * 0.4)
  }
  const t0 = performance.now()
  // 30 fotogramas por segundo como mucho, y nada mientras la ventana está oculta o el juego en marcha.
  let ultimo = 0
  const fotograma = (ahora: number) => {
    const jugando = document.body.classList.contains('tv-jugando')
    if (!document.hidden && !jugando && ahora - ultimo >= 33) {
      ultimo = ahora
      ajustar(); gl.uniform1f(uT, (ahora - t0) / 1000); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    }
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
