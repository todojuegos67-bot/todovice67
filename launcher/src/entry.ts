// TodoVice 67: el lanzador propio es el que se abre siempre.
// "Todas las opciones" abre el panel completo heredado de VODKA, con un botón para volver.
const avanzado = (() => {
  try { return localStorage.getItem('tv67.avanzado') === '1' } catch { return false }
})()

if (location.hash === '#metricas') {
  void import('./vice/metricas').then(m => m.iniciarPanel())
} else if (avanzado) {
  void import('./main').then(() => {
    const volver = document.createElement('button')
    volver.className = 'tv-volver'
    volver.textContent = '← Volver a TodoVice 67'
    volver.style.cssText = 'position:fixed;left:50%;bottom:14px;transform:translateX(-50%);z-index:99999;' +
      'padding:10px 22px;border-radius:999px;border:1px solid #ff5fb8;background:linear-gradient(90deg,#ff3fa4,#8b5cf6);' +
      'color:#fff;font:700 14px system-ui,sans-serif;cursor:pointer;box-shadow:0 0 18px #ff3fa480'
    volver.onclick = () => {
      try { localStorage.removeItem('tv67.avanzado') } catch { /* sesión */ }
      location.reload()
    }
    document.body.appendChild(volver)
  })
} else {
  void import('./vice/vice')
}
