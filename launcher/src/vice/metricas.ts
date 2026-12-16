// TodoVice 67 — panel de métricas (F8) al estilo del de Demon's Souls:
// arriba en el centro, sin fondo, Consolas Bold, FPS grande, filas con nombre gris y valor en color, gráfica de 60 s.
import { invoke } from '@tauri-apps/api/core'
import { emit, listen } from '@tauri-apps/api/event'

type Gpu = { uso: number; temperatura: number; relojMhz: number; vramUsadaMb: number; vramTotalMb: number }
type Muestra = { cpu: number; ramUsadaGb: number; ramTotalGb: number; commitUsadoGb: number; commitTotalGb: number; gpu: Gpu | null }
export type EstadoJuego = {
  fps: number; ms: number; render: string; salida: string; reescalador: string; modo: string; modelo: string; fg: string; perfil: string; generados?: number
}

const verde = '#32cd32', rojo = '#ff0000', azul = '#00bfff', naranja = '#ffa500', blanco = '#ffffff', caqui = '#f0e68c', oro = '#ffd700'
const uso = (u: number, t: number) => { const f = t > 0 ? u / t : 0; return f < .7 ? verde : f < .85 ? oro : f < .95 ? naranja : rojo }

let muestra: Muestra | undefined
let juego: EstadoJuego | undefined
const grafica: number[] = []

function pintar(): void {
  const filas: [string, string, string][] = []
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
  if (juego?.reescalador) {
    const col = juego.reescalador === 'DLSS' ? verde : juego.reescalador.startsWith('FSR') ? rojo : juego.reescalador === 'XeSS' ? azul : naranja
    filas.push(['Escala', juego.modo ? `${juego.reescalador} · ${juego.modo}` : juego.reescalador, col])
    if (juego.render) filas.push(['Resol.', `${juego.render} → ${juego.salida}`, col])
    if (juego.modelo) filas.push(['Modelo', juego.modelo, col])
  }
  if (juego?.fg) filas.push(['FG', juego.fg, juego.fg.includes('DLSS') ? verde : rojo])
  if (juego?.perfil) filas.push(['', juego.perfil, caqui])
  // FPS reales (los que hace el juego) y, con frame generation, los que se ven en pantalla (reales + inventados).
  const reales = juego?.fps ? Math.round(juego.fps) : 0
  const gen = juego?.generados ?? 0
  const fps = reales ? `FPS ${reales}` : ''
  if (reales && gen > 0) {
    filas.unshift(['Con FG', `${reales * (gen + 1)} FPS (x${gen + 1})`, juego!.fg.includes('DLSS') ? verde : rojo],
      ['Inventados', `${reales * gen} FPS`, caqui])
  }
  const fpsCol = juego?.fg ? (juego.fg.includes('DLSS') ? verde : rojo) : blanco
  const max = 40, w = 300, h = 90
  const y = (ms: number) => h - Math.min(ms, max) / max * h
  const puntos = grafica.map((v, i) => `${(i / 59) * w},${y(v)}`).join(' ')
  document.getElementById('app')!.innerHTML = `
  <div class="mt-panel">
    <div class="mt-titulo">TodoVice 67 · GTA VI</div>
    ${fps ? `<div class="mt-fps" style="color:${fpsCol}">${fps}</div><div class="mt-sub">reales</div>` : ''}
    ${filas.map(([n, v, c]) => `<div class="mt-fila"><span class="mt-n">${n}</span><span style="color:${c}">${v}</span></div>`).join('')}
    <svg class="mt-graf" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">
      ${[8.3, 16.7, 33.3].map(l => `<line x1="0" x2="${w}" y1="${y(l)}" y2="${y(l)}" stroke="#ffffff40" stroke-dasharray="3 4"/>`).join('')}
      ${grafica.length > 1 ? `<polyline points="${puntos}" fill="none" stroke="${verde}" stroke-width="2"/>` : ''}
    </svg>
    <div class="mt-leyenda">60 s · 8,3 / 16,7 / 33,3 ms</div>
  </div>`
}

const css = `
html,body,#app{margin:0;background:transparent!important;overflow:hidden;user-select:none}
.mt-panel{position:fixed;top:calc(10px * var(--s));left:50%;transform:translateX(-50%);min-width:calc(320px * var(--s));
  font:700 calc(15px * var(--s))/1.12 Consolas,"Cascadia Mono",monospace;color:#fff;
  text-shadow:0 0 3px #000,0 1px 2px #000,1px 0 2px #000,-1px 0 2px #000}
.mt-titulo{font-size:calc(16px * var(--s));color:#ff3fa4;text-align:center;margin-bottom:calc(2px * var(--s))}
.mt-sub{text-align:center;font-size:calc(12px * var(--s));opacity:.75;margin-top:-2px}
.mt-fps{font-size:calc(34px * var(--s));text-align:center;line-height:1.1}
.mt-fila{display:flex;gap:calc(10px * var(--s))}
.mt-n{color:#969696;min-width:calc(90px * var(--s))}
.mt-graf{width:100%;height:calc(90px * var(--s));margin-top:calc(4px * var(--s));filter:drop-shadow(0 0 2px #000)}
.mt-leyenda{font-size:calc(10px * var(--s));color:#969696;text-align:center}`

export function iniciarPanel(): void {
  const st = document.createElement('style'); st.textContent = css; document.head.append(st)
  const escala = () => document.documentElement.style.setProperty('--s', String(Math.min(2.5, Math.max(1, innerHeight / 1080))))
  escala(); addEventListener('resize', escala)
  void listen<EstadoJuego>('metricas-estado', ({ payload }) => {
    juego = payload
    if (payload.ms > 0) { grafica.push(payload.ms); while (grafica.length > 60) grafica.shift() }
    pintar()
  })
  void emit('metricas-pide')
  const tick = async () => { try { muestra = await invoke<Muestra>('metricas_muestra') } catch { /* sin datos */ } pintar() }
  void tick(); setInterval(() => void tick(), 1000)
}
