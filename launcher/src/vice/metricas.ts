// TodoVice 67 — panel de métricas (F8) al estilo del de Demon's Souls:
// arriba en el centro, sin fondo, Consolas Bold, FPS grande, filas con nombre gris y valor en color, gráfica de 60 s.
import { invoke } from '@tauri-apps/api/core'
import { emit, listen } from '@tauri-apps/api/event'

type Gpu = { uso: number; temperatura: number; relojMhz: number; vramUsadaMb: number; vramTotalMb: number }
type Muestra = { cpu: number; ramUsadaGb: number; ramTotalGb: number; commitUsadoGb: number; commitTotalGb: number; gpu: Gpu | null }
export type EstadoJuego = {
  fps: number; ms: number; render: string; salida: string; reescalador: string; modo: string; modelo: string; fg: string; perfil: string; generados?: number; picos?: number; muestra?: number; fsrVersion?: string; fallo?: string; compilando?: number
}

const verde = '#32cd32', rojo = '#ff0000', azul = '#00bfff', naranja = '#ffa500', blanco = '#ffffff', caqui = '#f0e68c', oro = '#ffd700'
const uso = (u: number, t: number) => { const f = t > 0 ? u / t : 0; return f < .7 ? verde : f < .85 ? oro : f < .95 ? naranja : rojo }

let muestra: Muestra | undefined
let juego: EstadoJuego | undefined
const media: number[] = [], picos: number[] = []
let ultimaMuestra = -1
// FPS mostrados suavizados (media de unos 3 s) para que el número no salte cada segundo.
let fpsSuave = 0

function pintar(): void {
  const filas: [string, string, string][] = []
  if (juego?.compilando) filas.push(['FSR 4', `compilando shaders… ${juego.compilando} s (no está colgado, espera)`, naranja])
  const g = muestra?.gpu
  if (g) {
    filas.push(['GPU', `${String(g.uso).padStart(3)} %   ${g.temperatura} C`, naranja])
    filas.push(['GPU reloj', `${g.relojMhz} MHz`, naranja])
    filas.push(['VRAM', `${(g.vramUsadaMb / 1024).toFixed(1)} / ${(g.vramTotalMb / 1024).toFixed(0)} GB`, uso(g.vramUsadaMb, g.vramTotalMb)])
  } else filas.push(['GPU', '(sin nvidia-smi)', naranja])
  if (muestra) {
    filas.push(['CPU', `${String(Math.round(muestra.cpu)).padStart(3)} %`, naranja])
    filas.push(['RAM', `${muestra.ramUsadaGb.toFixed(1)} / ${muestra.ramTotalGb.toFixed(0)} GB`, uso(muestra.ramUsadaGb, muestra.ramTotalGb)])
    const c = muestra.commitTotalGb > 0 ? muestra.commitUsadoGb / muestra.commitTotalGb : 0
    filas.push(['Commit', `${muestra.commitUsadoGb.toFixed(1)} / ${muestra.commitTotalGb.toFixed(0)} GB`, c > .9 ? rojo : uso(muestra.commitUsadoGb, muestra.commitTotalGb)])
  }
  if (juego?.ms) filas.push(['Frame', `${juego.ms.toFixed(1)} ms`, naranja])
  if (juego) {
    // Siempre las cuatro filas, aunque el reescalador no haya arrancado: así se ve qué pasa.
    const r = juego.reescalador || 'Apagado'
    const col = r.startsWith('DLSS') ? verde : r.startsWith('FSR') ? rojo : r.startsWith('XeSS') ? azul : naranja
    filas.push(['Resolución', juego.render || juego.salida || '—', col])
    filas.push(['Reescalado', r, col])
    filas.push(['Calidad', juego.modo || '—', col])
    filas.push(['Res. final', juego.salida || '—', col])
    if (juego.modelo) filas.push(['Modelo', juego.modelo, col])
  }
  const gen = juego?.generados ?? 0
  const fgCol = juego?.fg.includes('DLSS') ? verde : rojo
  if (juego?.fg) {
    filas.push(['FG', juego.fg, fgCol])
    if (gen > 0) filas.push(['FG ahora', `x${gen + 1}`, fgCol])
  }
  if (juego?.perfil) filas.push(['', juego.perfil, caqui])
  // Como en Demon's Souls: los FPS que se ven en grande y, con frame generation, los reales al lado.
  const reales = fpsSuave
  const fps = reales > 0 ? (gen > 0 ? `FPS ${Math.round(reales * (gen + 1))}  (real ${Math.round(reales)})` : `FPS ${Math.round(reales)}`) : ''
  const fpsCol = gen > 0 ? fgCol : blanco
  const tope = 40, w = 300, h = 90
  const y = (ms: number) => h - Math.min(ms, tope) / tope * h
  const linea = (lista: number[]) => {
    const x0 = w - (lista.length - 1) * (w / 59)
    return lista.map((v, i) => `${x0 + i * (w / 59)},${y(v)}`).join(' ')
  }
  document.getElementById('app')!.innerHTML = `
  <div class="mt-panel">
    <div class="mt-titulo">TodoVice 67 · GTA VI</div>
    ${filas.map(([n, v, c]) => n ? `<div class="mt-fila"><span class="mt-n">${n}</span><span style="color:${c}">${v}</span></div>` : `<div class="mt-fila" style="color:${c}">${v}</div>`).join('')}
    ${fps ? `<div class="mt-fps" style="color:${fpsCol}">${fps}</div>` : ''}
    <div class="mt-graf-caja">
      <div class="mt-leyenda">frametime (ms)  40   verde media, naranja picos</div>
      <svg class="mt-graf" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">
        ${[8.3, 16.7, 33.3].map(l => `<line x1="0" x2="${w}" y1="${y(l)}" y2="${y(l)}" stroke="#3c3c3c" stroke-width="1"/>`).join('')}
        <text x="2" y="${y(16.7) - 3}" fill="#808080" font-size="9">16.7</text>
        ${picos.length > 1 ? `<polyline points="${linea(picos)}" fill="none" stroke="#ff9628" stroke-width="2"/>` : ''}
        ${media.length > 1 ? `<polyline points="${linea(media)}" fill="none" stroke="#00ff00" stroke-width="2"/>` : ''}
      </svg>
    </div>
  </div>`
}

const css = `
html,body,#app{margin:0;background:transparent!important;overflow:hidden;user-select:none}
.mt-panel{position:fixed;top:calc(10px * var(--s));left:50%;transform:translateX(-50%);min-width:calc(320px * var(--s));
  font:700 calc(15px * var(--s))/1.12 Consolas,"Cascadia Mono",monospace;color:#fff;
  text-shadow:0 0 3px #000,0 1px 2px #000,1px 0 2px #000,-1px 0 2px #000}
.mt-titulo{font-size:calc(16px * var(--s));color:#ff3fa4;text-align:center;margin-bottom:calc(2px * var(--s))}
.mt-sub{text-align:center;font-size:calc(12px * var(--s));opacity:.75;margin-top:-2px}
.mt-fps{font-size:calc(34px * var(--s));line-height:1.1;margin-top:calc(2px * var(--s))}
.mt-fila{display:flex;gap:calc(10px * var(--s))}
.mt-n{color:#969696;min-width:calc(90px * var(--s))}
.mt-graf-caja{margin-top:calc(8px * var(--s))}
.mt-graf{width:100%;height:calc(90px * var(--s));display:block}
.mt-leyenda{font-size:calc(10px * var(--s));color:#808080}`

export function iniciarPanel(): void {
  const st = document.createElement('style'); st.textContent = css; document.head.append(st)
  const escala = () => document.documentElement.style.setProperty('--s', String(Math.min(2.5, Math.max(1, innerHeight / 1080))))
  escala(); addEventListener('resize', escala)
  void listen<EstadoJuego>('metricas-estado', ({ payload }) => {
    juego = payload
    if (payload.muestra !== undefined && payload.muestra !== ultimaMuestra && payload.ms > 0) {
      ultimaMuestra = payload.muestra
      media.push(payload.ms); picos.push(payload.picos ?? payload.ms)
      const ahora = payload.fps > 0 ? payload.fps : 0
      fpsSuave = fpsSuave > 0 && ahora > 0 ? fpsSuave * 0.66 + ahora * 0.34 : ahora
      while (media.length > 60) { media.shift(); picos.shift() }
    }
    pintar()
  })
  void emit('metricas-pide')
  const tick = async () => { try { muestra = await invoke<Muestra>('metricas_muestra') } catch { /* sin datos */ } pintar() }
  void tick(); setInterval(() => void tick(), 1000)
}
