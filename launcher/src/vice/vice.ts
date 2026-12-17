// TodoVice 67 — lanzador propio (minimalista, estilo TodoSouls).
// Usa el mismo núcleo y los mismos comandos del backend que el panel de VODKA:
// bootstrap, load/save_settings, save_config, start/stop_process, install_runtimes.
import './vice.css'
import fondo from './fondo.webp'
import mascaras from './mascaras.png'
import mascaras2 from './mascaras2.png'
import { fondoVivo, relojDeArena } from './fondo-vivo'
import { invoke } from '@tauri-apps/api/core'
import { emit, listen } from '@tauri-apps/api/event'
import type { EstadoJuego } from './metricas'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { open as abrirDialogo } from '@tauri-apps/plugin-dialog'
import { ShaderStats } from '../shaderStats'
import { DESCRIPCIONES } from './descripciones'
import type { UpdateInfo, UpdateProgress, Bindings, BindingsPayload, Bootstrap, Config, Definition, Hardware, ProcessStatus, Values } from '../types'

type Fila =
  | { tipo: 'ajuste'; key: string; nombre: string }
  | { tipo: 'lanzamiento'; key: string; nombre: string; opciones: [string, string][] }
  | { tipo: 'grupo'; key: string; nombre: string }

const A = (key: string, nombre: string): Fila => ({ tipo: 'ajuste', key, nombre })
const G = (key: string, nombre: string): Fila => ({ tipo: 'grupo', key, nombre })
const L = (key: string, nombre: string, opciones: [string, string][]): Fila => ({ tipo: 'lanzamiento', key, nombre, opciones })
const SN: [string, string][] = [['true', 'Sí'], ['false', 'No']]
const NS: [string, string][] = [['false', 'No'], ['true', 'Sí']]

// ---- Grupos gráficos: un desplegable (Bajo/Medio/Alto/Ultra) que pone a la par todos los ajustes de lo que más consume.
type Nivel = 'low' | 'medium' | 'high' | 'ultra'
const niveles: Nivel[] = ['low', 'medium', 'high', 'ultra']
type GrupoGrafico = { key: string; nombre: string; calidades: string[]; numeros?: Record<string, Record<Nivel, string>> }
const gruposGraf: GrupoGrafico[] = [
  { key: 'g_texturas', nombre: 'Texturas', calidades: ['texture_quality', 'texture_streaming_quality', 'ped_max_texture_quality', 'ped_prop_max_texture_quality', 'vehicle_max_texture_quality', 'weapon_max_texture_quality'],
    numeros: { texture_detail: { ultra: 'full', high: 'full', medium: 'full', low: '1 level down' } } },
  { key: 'g_sombras', nombre: 'Sombras', calidades: ['directional_shadow_quality', 'local_shadow_quality', 'shadow_soft_shadows', 'shadow_grass_shadows', 'shadow_alpha_shadow_quality'] },
  { key: 'g_luz', nombre: 'Iluminación', calidades: ['lighting_quality', 'global_illumination_quality', 'volumetrics_lighting_quality', 'subsurface_scatter_quality'] },
  // Sin resoluciones de reflejos ni muestras: cambiar tamaños de búfer en marcha tiró el juego (crash 16/12 03:55).
  { key: 'g_reflejos', nombre: 'Reflejos', calidades: ['reflection_quality', 'mirror_quality'] },
  { key: 'g_volumetricos', nombre: 'Niebla y volumétricos', calidades: ['volumetrics_quality', 'particle_quality'] },
  { key: 'g_agua', nombre: 'Agua', calidades: ['water_quality', 'water_lighting_quality', 'water_simulation_quality', 'water_surface_wave_sim_quality', 'water_tessellation_quality'] },
  { key: 'g_vegetacion', nombre: 'Vegetación y detalle', calidades: ['tree_quality', 'tessellation', 'pom_quality', 'decal_quality', 'imposter_quality', 'fur_display_quality', 'hair_simulation_quality'] },
  { key: 'g_distancia', nombre: 'Distancia y población', calidades: [],
    // Ultra de verdad: más allá de la consola (100 % = Series X). Hierba y objetos lejanos
    // con más detalle para que la vegetación no aparezca de golpe.
    numeros: { draw_scale: { ultra: '125%', high: '100%', medium: '80%', low: '70%' },
      // grass_lod / lod_scale fuera: son ajustes "sin probar" de VODKA y a 1,5 el juego se cerró dos veces en la misma función
      // (larp-image+0x4eab97e, lee una tabla de recursos fuera de memoria; 16/12).
      lod_scale: { ultra: 'default', high: 'default', medium: 'default', low: 'default' }, grass_lod: { ultra: 'default', high: 'default', medium: 'default', low: 'default' },
      crowd_density: { ultra: '100%', high: '85%', medium: '65%', low: '50%' }, traffic_density: { ultra: '100%', high: '85%', medium: '65%', low: '50%' } } },
  { key: 'g_rt', nombre: 'Ray tracing', calidades: ['bvh_quality', 'rt_directional_shadows', 'rt_local_shadows'] },
]
function gruposGraficos(): Fila[] { return gruposGraf.map(g => G(g.key, g.nombre)) }

// Todas las opciones de VODKA, ordenadas por apartados y en español.
const modoF1 = location.hash === '#f1'
const ingles = !(navigator.language || 'es').toLowerCase().startsWith('es')
const EN: Record<string, string> = {
  'Salir del juego': 'Quit game', 'Texturas': 'Textures', 'Sombras': 'Shadows', 'Iluminación': 'Lighting', 'Reflejos': 'Reflections', 'Niebla y volumétricos': 'Fog and volumetrics', 'Agua': 'Water', 'Vegetación y detalle': 'Vegetation and detail', 'Distancia y población': 'Distance and population', 'Ray tracing': 'Ray tracing', 'Preset': 'Preset', 'aplicado': 'applied', 'Nitidez del reescalador': 'Upscaler sharpness', 'Nitidez (RCAS/CAS)': 'Sharpness (RCAS/CAS)', 'Pulsa otra vez para salir del juego': 'Press again to quit the game', 'Mando': 'Controller', 'Trucos': 'Cheats', 'Invencible': 'Invincible', 'Dinero +250.000': 'Money +250,000', 'Trucos con ViceMenu (F4 abre su menú completo).': 'Cheats via ViceMenu (F4 opens its full menu).', 'Todas las armas': 'All weapons', 'Vehículo delante': 'Vehicle in front', 'Crear': 'Spawn', 'Dar': 'Give', 'En pruebas: los trucos aún no actúan en el juego.': 'Testing: cheats do not affect the game yet.', 'Truco enviado: ': 'Cheat sent: ', 'mover': 'move', 'pestañas': 'tabs', 'cerrar': 'close',
  'Calidad gráfica': 'Graphics quality', 'Pantalla': 'Display', 'Gráficos': 'Graphics', 'Teclado y ratón': 'Keyboard and mouse',
  'Reescalado y frame generation': 'Upscaling and frame generation', 'Preset gráfico': 'Graphics preset', 'Ultra (PC)': 'Ultra (PC)', 'Perfil base': 'Base profile', 'Calidad PC': 'PC quality',
  'Series S (ligero)': 'Series S (light)', 'Series X (calidad)': 'Series X (quality)', 'Personalizado': 'Custom', 'Bajo': 'Low', 'Medio': 'Medium',
  'Alto': 'High', 'Ultra': 'Ultra', 'Predeterminado': 'Default', 'Límite de FPS': 'FPS limit', 'Sin límite': 'Unlimited', 'Sí': 'Yes', 'No': 'No',
  'Cerrar (F1 / Esc)': 'Close (F1 / Esc)', 'Se aplica al momento': 'Applies at once', 'Al reiniciar el juego': 'On next game start',
  'Iconos de botones': 'Button prompts', 'Automático': 'Automatic', 'Teclado': 'Keyboard', 'Sensibilidad del ratón': 'Mouse sensitivity',
  'Invertir eje Y': 'Invert Y axis', 'Correr': 'Sprint', 'Pulsar': 'Press', 'Mantener': 'Hold', 'Toques': 'Taps', 'Mantener (alt.)': 'Hold (alt.)',
  'Conducir con teclado': 'Keyboard driving', 'Rueda cambia de arma': 'Wheel switches weapon', 'Puntería 1:1 con ratón': '1:1 mouse aim',
  'Asignar teclas': 'Key bindings', 'Cambiar teclas': 'Change keys', 'Opciones': 'Options', 'Preset ': 'Preset ', ' aplicado.': ' applied.',
}
const trad = (es: string) => (ingles ? EN[es] ?? es : es)

type Pestana = 'graficos' | 'pantalla' | 'teclado' | 'juego' | 'avanzado' | 'trucos'
const grupos: { id: string; titulo: string; filas: Fila[]; pestana?: Pestana }[] = [
  { id: 'basico', titulo: 'Calidad gráfica', pestana: 'graficos', filas: [
    ...gruposGraficos(), A('motion_blur', 'Desenfoque de movimiento'),
    L('anisotropy', 'Filtrado de texturas (al arrancar)', [['0', 'Como el juego'], ['4', 'Anisotrópico x4'], ['8', 'Anisotrópico x8'], ['16', 'Anisotrópico x16']]),
    L('mipBias', 'Nitidez de texturas (al arrancar)', [['', 'Auto con reescalador (recomendada)'], ['101', 'Máxima con reescalador (NVIDIA)'], ['-0.5', 'Fija: nítidas'], ['-1', 'Fija: extra nítidas'], ['0', 'No (como el juego)']]),
  ] },
  // Ajustes sueltos que complementan a los grupos: solo en el perfil PC (en Xbox, bloqueados).
  { id: 'detalle', pestana: 'graficos', titulo: 'Ajustes PC (detalle)', filas: [
    A('draw_scale', 'Distancia de dibujado'), A('crowd_density', 'Densidad de peatones'), A('traffic_density', 'Densidad de tráfico'),
    A('texture_detail', 'Detalle de texturas'), A('tessellation', 'Teselación'), A('shadow_soft_shadows', 'Sombras suaves'),
    A('shadow_grass_shadows', 'Sombras de la hierba'), A('pom_quality', 'Relieve de superficies'), A('subsurface_scatter_quality', 'Luz en la piel'),
    A('particle_quality', 'Partículas'), A('mirror_quality', 'Reflejos en espejos'), A('depth_of_field', 'Profundidad de campo'),
    A('motion_blur', 'Desenfoque de movimiento'), A('vignette', 'Viñeta'), A('heat_haze', 'Distorsión del calor'),
    // Nitidez a distancia (como Bogdy: distancia de texturas 1,5 y árboles lejanos): detalle de textura más lejos.
    A('tex_lod_scale_global', 'Distancia de texturas'), A('tex_lod_scale_lod', 'Texturas de lo lejano (árboles)'), A('imposter_quality', 'Árboles y objetos lejanos'),
    A('tex_lod_scale_hd', 'Nitidez de personajes (texturas HD)'),
    A('water_quality', 'Calidad del agua'), A('water_reflection_ssr', 'Reflejos del agua'), A('water_tessellation_quality', 'Olas del agua (teselación)'),
  ] },
  { id: 'pantalla', pestana: 'pantalla', titulo: 'Resolución y pantalla', filas: [
    A('resolution', 'Resolución'), A('display_mode', 'Modo de pantalla'), L('fpsLimit', 'Límite de FPS', [['0', 'Ilimitado'], ['30', '30'], ['40', '40'], ['60', '60'], ['90', '90'], ['120', '120'], ['144', '144'], ['165', '165'], ['240', '240']]), A('hdr', 'HDR'),
    L('vsync', 'Sincronización vertical', NS), L('allowTearing', 'Permitir tearing (menos retardo)', SN), A('sync_interval', 'Intervalo de sincronía'),
    L('ultrawide', 'Ultrapanorámico', NS), A('gamma', 'Gamma'),
  ] },
  { id: 'reescalado', pestana: 'graficos', titulo: 'Reescalado y nitidez', filas: [
    A('upscaler', 'Reescalador'), A('upscaler_sharpening', 'Nitidez (RCAS/CAS)'), A('upscaler_mode', 'Calidad del reescalador'), A('upscaler_sharpener', 'Tipo de nitidez DLSS'),
    L('dlssPreset', 'Modelo de DLSS', [['default', 'Predeterminado (K)'], ['M', 'M'], ['L', 'L'], ['K', 'K']]),
    A('ray_reconstruction', 'Ray Reconstruction'), A('neural_rendering', 'Neural Rendering (DLSS 5)'), A('neural_rendering_scale', 'Resolución de Neural Rendering'),
    A('scaling_mode', 'Escala de render del juego'), A('taa', 'Antialiasing temporal')
  ] },
  { id: 'fg', pestana: 'graficos', titulo: 'Frame generation y anti-lag', filas: [
    A('frame_generation', 'Frame generation'), A('frame_generator', 'Generador'), L('antilagTv', 'Anti-lag', [['off', 'No'], ['reflex', 'NVIDIA Reflex'], ['ultra', 'Antilag Ultra (TodoVice)']]),
    A('frame_warp', 'Reflex 2 Frame Warp'), A('frame_warp_reach', 'Alcance de Frame Warp'), L('useMfgUnlocker', 'Desbloqueo multi-FG (RTX 40)', SN),
  ] },
  { id: 'calidad', titulo: 'Opciones gráficas del juego', filas: [
    A('graphics_quality_preset', 'Preset interno del juego'), A('lighting_quality', 'Iluminación'), A('global_illumination_quality', 'Iluminación global'),
    A('reflection_quality', 'Reflejos'), A('mirror_quality', 'Espejos'), A('volumetrics_quality', 'Volumétricos'), A('volumetrics_lighting_quality', 'Luz volumétrica'),
    A('volumetrics_raymarch_resolution_unclamped', 'Volumétricos a resolución completa'), A('particle_quality', 'Partículas'), A('decal_quality', 'Calcomanías'),
    A('tessellation', 'Teselación'), A('pom_quality', 'Relieve (parallax)'), A('subsurface_scatter_quality', 'Piel (subsurface)'), A('alpha_transmission', 'Luz a través de superficies'),
    A('deepsurface_quality', 'Superficies profundas'), A('tree_quality', 'Árboles'), A('tree_tessellation_enabled', 'Teselación de árboles'), A('imposter_quality', 'Impostores lejanos'),
    A('timecycle_quality', 'Ciclo día/noche'), A('fur_display_quality', 'Pelaje'), A('hair_simulation_quality', 'Simulación de pelo'), A('hair_gpu_memory_budget', 'Memoria para el pelo'),
    A('damage_models_enabled', 'Modelos de daño'), A('ssro_sample_count', 'Muestras en pantalla'), A('lens_flares_screen_res_div_exponent', 'Resolución de destellos'),
    A('vrs_enabled', 'Sombreado variable (VRS)'), A('map_msaa', 'Antialiasing del mapa'),
  ] },
  { id: 'sombras', titulo: 'Sombras y trazado de rayos', filas: [
    A('directional_shadow_quality', 'Sombras del sol'), A('local_shadow_quality', 'Sombras locales'), A('directional_screen_space_shadow_quality', 'Sombras del sol en pantalla'),
    A('shadow_soft_shadows', 'Sombras suaves'), A('shadow_long_shadows', 'Sombras largas'), A('shadow_grass_shadows', 'Sombras de la hierba'),
    A('shadow_particle_shadows', 'Sombras de partículas'), A('shadow_alpha_shadow_quality', 'Sombras translúcidas'), A('shadow_alpha_tinted_shadows', 'Sombras translúcidas de color'),
    A('world_height_shadow_quality', 'Sombras del terreno'), A('rt_directional_shadows', 'Sombras del sol con RT'), A('rt_local_shadows', 'Sombras locales con RT'),
    A('rt_dynamic_shadows', 'Sombras en movimiento con RT'), A('rt_lod_light_shadows', 'Luces lejanas con RT'), A('bvh_quality', 'Calidad de estructura RT'),
  ] },
  { id: 'texturas', titulo: 'Texturas y distancia de dibujado', filas: [
    A('texture_quality', 'Texturas'), A('texture_detail', 'Detalle de texturas'), A('texture_streaming_quality', 'Carga de texturas'), A('manual_mip_bias', 'Nitidez de texturas (mip)'),
    A('max_tex_upgrades_per_frame', 'Mejoras de textura por fotograma'), A('ped_max_texture_quality', 'Texturas de personas'), A('ped_prop_max_texture_quality', 'Texturas de accesorios'),
    A('vehicle_max_texture_quality', 'Texturas de vehículos'), A('weapon_max_texture_quality', 'Texturas de armas'), A('decoration_resolution_shift', 'Texturas decorativas'),
    A('draw_scale', 'Distancia de dibujado'), A('lod_scale', 'Detalle de objetos a distancia'), A('grass_lod', 'Distancia de la hierba'), A('small_cull_threshold', 'Ocultar objetos pequeños'),
    A('vehicle_lod_bias', 'Detalle de vehículos'), A('vehicle_hd_count', 'Vehículos en alta calidad'),
    A('tex_lod_scale_global', 'Distancia de texturas (todas)'), A('tex_lod_scale_buildings', 'Distancia de texturas: edificios'), A('tex_lod_scale_objects', 'Distancia de texturas: objetos'),
    A('tex_lod_scale_hd', 'Distancia de texturas: modelos HD'), A('tex_lod_scale_orphan_hd', 'Distancia de texturas: HD sueltos'), A('tex_lod_scale_mat_high', 'Distancia de texturas: material alto'),
    A('tex_lod_scale_mat_med', 'Distancia de texturas: material medio'), A('tex_lod_scale_mat_low', 'Distancia de texturas: material bajo'), A('tex_lod_scale_lod', 'Distancia de texturas: lejanas'),
    A('tex_lod_scale_slod1', 'Muy lejanas 1'), A('tex_lod_scale_slod2', 'Muy lejanas 2'), A('tex_lod_scale_slod3', 'Muy lejanas 3'), A('tex_lod_scale_slod4', 'Muy lejanas 4'),
  ] },
  { id: 'agua', titulo: 'Agua', filas: [
    A('water_quality', 'Agua'), A('water_lighting_quality', 'Luz del agua'), A('water_simulation_quality', 'Simulación del agua'), A('water_surface_wave_sim_quality', 'Olas'),
    A('water_tessellation_quality', 'Teselación del agua'), A('water_reflection_ssr', 'Reflejos en pantalla del agua'), A('water_reflection_res_x', 'Ancho de reflejos'), A('water_reflection_res_y', 'Alto de reflejos'),
  ] },
  { id: 'mundo', titulo: 'Mundo y población', filas: [
    A('crowd_density', 'Densidad de gente'), A('traffic_density', 'Densidad de tráfico'),
    L('weatherFix', 'Arreglo del clima dinámico', NS), L('rainFix', 'Arreglo de la lluvia', NS), A('rain_fix', 'Arreglo de lluvia (F10)'),
  ] },
  { id: 'efectos', titulo: 'Efectos', filas: [
    A('motion_blur', 'Desenfoque de movimiento'), A('motion_blur_limit', 'Límite del desenfoque'), A('motion_blur_scale', 'Intensidad del desenfoque'),
    A('depth_of_field', 'Profundidad de campo'), A('vignette', 'Viñeta'), A('aim_vignette', 'Viñeta al apuntar y correr'), A('dark_edges', 'Bordes oscuros'), A('heat_haze', 'Calima'),
  ] },
  { id: 'juego', pestana: 'juego', titulo: 'Juego', filas: [
    A('first_person', 'Primera persona'), A('first_person_fov', 'Campo de visión (1.ª persona)'),
    L('gameLanguage', 'Idioma del juego', [['auto', 'El de Windows'], ['es-ES', 'Español (España)'], ['es-MX', 'Español (Latinoamérica)'], ['en-US', 'English'], ['fr-FR', 'Français'], ['de-DE', 'Deutsch'], ['it-IT', 'Italiano'], ['pt-BR', 'Português (Brasil)'], ['pt-PT', 'Português (Portugal)']]),
    L('skipIntro', 'Saltar intros', SN), L('ultimateEdition', 'Ultimate Edition', NS), L('viceCityPack', 'Pack Vice City', NS),
  ] },
  { id: 'rendimiento', titulo: 'Rendimiento y sistema', filas: [
    L('subrenderWorkers', 'Hilos de render', [['0', 'Automático'], ['5', '5'], ['6', '6'], ['7', '7'], ['8', '8']]),
    L('asyncCompute', 'Cola de cómputo asíncrono', SN), A('async_compute_enabled', 'Cómputo asíncrono del juego'), A('transfer_queues_enabled', 'Colas de transferencia'),
    L('prepareMode', 'Preparación de shaders', [['full', 'Completa'], ['balanced', 'Equilibrada'], ['fast', 'Rápida']]), L('lazyPipelines', 'Compilar al vuelo', NS),
    A('desired_fps', 'FPS objetivo del juego'), L('perfOverlay', 'Métricas en pantalla (F8)', NS), A('panel_scale', 'Tamaño de las métricas'),
    L('hidePipelineBanner', 'Ocultar aviso de compilación', NS), L('autoMinimize', 'Minimizar el lanzador al jugar', SN),
    L('disableNativeMods', 'Desactivar mods nativos', NS), L('gpuCrashDiagnostics', 'Diagnóstico de cuelgues de GPU', NS),
  ] },
  { id: 'mando', pestana: 'juego', titulo: 'Mando de PlayStation', filas: [
    L('dsInput', 'Entrada', [['auto', 'Automática'], ['native', 'Nativa'], ['sdl', 'SDL']]), L('dsTriggers', 'Gatillos adaptativos', SN), L('dsHaptics', 'Vibración háptica (USB)', SN),
  ] },
]

// Menú F1 (dentro del juego): pocas opciones, las que se notan.
const gruposF1: { id: string; titulo: string; filas: Fila[]; pestana: Pestana }[] = [
  { id: 'f1-graf', titulo: 'Calidad gráfica', pestana: 'graficos', filas: [
    ...gruposGraficos(),
  ] },
  { ...grupos.find(g => g.id === 'detalle')!, pestana: 'graficos' as Pestana },
  { id: 'f1-pant', titulo: 'Reescalado y frame generation', pestana: 'graficos', filas: [
    A('upscaler', 'Reescalador'), A('upscaler_sharpening', 'Nitidez (RCAS/CAS)'), A('upscaler_mode', 'Calidad del reescalador'), A('frame_generation', 'Frame generation'),
    A('frame_generator', 'Generador'), L('antilagTv', 'Anti-lag', [['off', 'No'], ['reflex', 'NVIDIA Reflex'], ['ultra', 'Antilag Ultra (TodoVice)']]),
  ] },
]

// Presets gráficos: NO tocan el reescalador, su calidad ni la frame generation (los elige el jugador).
const calidades = ['texture_quality', 'directional_shadow_quality', 'local_shadow_quality', 'lighting_quality',
  'reflection_quality', 'volumetrics_quality', 'water_quality', 'particle_quality'] as const
type Preset = { id: string; nombre: string; consola: string; nivel: string; texturas: string; distancia: string; densidad: string }
// Ultra (PC) = por encima de la Series X. Xbox Series X / S = todo como en la consola.
// Si se toca cualquier grupo, el preset pasa a Personalizado.
// Perfil base: PC (Ultra al entrar, el único con calidad editable), o Xbox Series X / S
// (todo como la consola, sin tocar).
const presets: Preset[] = [
  { id: 'pc', nombre: 'PC', consola: 'series-x', nivel: 'ultra', texturas: 'full', distancia: '125%', densidad: '100%' },
  { id: 'series-x', nombre: 'Xbox Series X', consola: 'series-x', nivel: 'default', texturas: 'full', distancia: '100%', densidad: '100%' },
  { id: 'series-s', nombre: 'Xbox Series S', consola: 'series-s', nivel: 'default', texturas: 'full', distancia: '100%', densidad: '100%' },
]

const textos: Record<string, string> = {
  default: 'Predeterminado', off: 'No', on: 'Sí', boost: 'Sí + Boost', borderless: 'Ventana sin bordes', windowed: 'Ventana',
  native: 'Nativa (DLAA)', 'ultra quality': 'Ultra calidad', quality: 'Calidad', balanced: 'Equilibrado', performance: 'Rendimiento',
  'ultra performance': 'Ultra rendimiento', dlss: 'NVIDIA DLSS', fsr: 'AMD FSR', xess: 'Intel XeSS', low: 'Bajo', medium: 'Medio',
  high: 'Alto', ultra: 'Ultra', full: 'Completo', '1 level down': '1 nivel menos', '2 levels down': '2 niveles menos',
}
const texto = (v: string) => textos[v] ?? v

const s = {
  boot: undefined as Bootstrap | undefined,
  config: undefined as unknown as Config,
  defs: new Map<string, Definition>(),
  valores: {} as Values,
  hardware: undefined as Hardware | undefined,
  proceso: undefined as ProcessStatus | undefined,
  shaders: new ShaderStats(),
  jugarTrasShaders: false,
  componentesFaltan: 0,
  teclas: undefined as BindingsPayload | undefined,
  aviso: '',
  abriendo: false,
  pestana: 'graficos' as Pestana,
  metricas: { fps: 0, ms: 0, render: '', salida: '', reescalador: '', modo: '', modelo: '', fg: '', perfil: '', generados: 0 } as EstadoJuego,
  foco: 0,
  salirPendiente: false,
  actualizacion: undefined as UpdateInfo | undefined,
  progresoAct: undefined as UpdateProgress | undefined,
}

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null
const esc = (t: string) => t.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]!)
const preparado = () => { try { return localStorage.getItem('tv67.shaders') === s.config.paths.gameDir } catch { return false } }
const marcarPreparado = () => { try { localStorage.setItem('tv67.shaders', s.config.paths.gameDir) } catch { /* sesión */ } }

function aviso(t: string, error = false): void {
  s.aviso = t
  const el = $('tv-aviso')
  if (el) { el.textContent = t; el.hidden = !t; el.classList.toggle('error', error) }
}

const valor = (key: string) => s.valores[key] ?? 'default'
function lanzamiento(key: string): string {
  if (key === 'antilagTv') return s.config.launch.fpsLimit === 1 ? 'ultra' : valor('reflex') !== 'off' ? 'reflex' : 'off'
  const v = (s.config.launch as unknown as Record<string, unknown>)[key]; return v === null || v === undefined ? '' : String(v) }

function opcionesSelect(actual: string, opciones: [string, string][]): string {
  return opciones.map(([v, n]) => `<option value="${esc(v)}"${v === actual ? ' selected' : ''}>${esc(n)}</option>`).join('')
}

function filaHtml(f: Fila): string {
  if (f.tipo === 'lanzamiento') {
    return `<label class="tv-fila"><span>${esc(f.nombre)}</span>
      <select data-lanz="${f.key}">${opcionesSelect(lanzamiento(f.key), f.opciones)}</select></label>`
  }
  if (f.tipo === 'grupo') {
    const ops: [string, string][] = niveles.slice().reverse().map(n => [n, ingles ? n[0].toUpperCase() + n.slice(1) : texto(n)])
    const v = nivelDeGrupo(gruposGraf.find(g => g.key === f.key)!)
    // En PC solo niveles de PC; la opción de consola solo se ve (bloqueada) en los perfiles Xbox.
    if (!esPc()) {
      // Perfil Xbox: empieza en el valor de la consola y se puede cambiar a cualquier nivel.
      const xbox = presetActual() === 'series-s' ? 'Xbox Series S' : 'Xbox Series X'
      return `<label class="tv-fila"><span>${esc(trad(f.nombre))}</span><select data-grupo="${f.key}">${opcionesSelect(v, [['default', xbox], ...ops])}</select></label>`
    }
    const lista: [string, string][] = ops
    return `<label class="tv-fila"><span>${esc(trad(f.nombre))}</span><select data-grupo="${f.key}" ${esPc() ? '' : 'disabled title="Solo en el perfil PC"'}>${opcionesSelect(v, lista)}</select></label>`
  }
  const def = s.defs.get(f.key)
  if (!def) return ''
  // Ajustes que el juego solo lee al arrancar (la resolución): se guardan en la configuración del
  // lanzador, no en settings.ini (allí se rechazan y volvían a "Predeterminado").
  if (def.launchOnly && f.key in (s.config.launch as unknown as Record<string, unknown>)) {
    const ops: [string, string][] = [['default', ingles ? 'Default' : texto('default')], ...def.choices.map(c => [c, c] as [string, string])]
    return `<label class="tv-fila" title="${esc(ingles ? def.description : DESCRIPCIONES[def.description] ?? def.description)}"><span>${esc(ingles ? def.label : f.nombre)}</span>
      <select data-lanz="${f.key}">${opcionesSelect(lanzamiento(f.key) || 'default', ops)}</select></label>`
  }
  if (f.key === 'upscaler_sharpening') {
    // Deslizador: de "sin nitidez" a 1.0, el valor exacto que usa el reescalador (RCAS/CAS).
    const ops = def.choices
    const v = valor(f.key), i = Math.max(0, ops.indexOf(v === 'default' ? '0.3' : v))
    const txt = (o: string) => o === 'off' ? (ingles ? 'Off' : 'Sin nitidez') : Math.round(Number(o) * 100) + ' %'
    return `<label class="tv-fila tv-deslizador" title="${esc(ingles ? def.description : DESCRIPCIONES[def.description] ?? def.description)}"><span>${esc(ingles ? def.label : f.nombre)}</span>
      <span class="tv-desl"><input type="range" data-ajuste-rango="${f.key}" min="0" max="${ops.length - 1}" step="1" value="${i}" data-ops="${esc(ops.join('|'))}">
      <b class="tv-desl-v">${txt(ops[i])}</b></span></label>`
  }
  const ops: [string, string][] = [['default', ingles ? 'Default' : texto('default')], ...def.choices.map(c => [c, ingles && c !== 'fsr' ? c : texto(c)] as [string, string])]
  return `<label class="tv-fila" title="${esc(ingles ? def.description : DESCRIPCIONES[def.description] ?? def.description)}"><span>${esc(ingles ? def.label : f.nombre)}</span>
    <select data-ajuste="${f.key}">${opcionesSelect(valor(f.key), ops)}</select></label>`
}

function tecladoHtml(): string {
  const b = s.teclas?.bindings
  if (!b) return `<details class="tv-grupo"><summary>Teclado y ratón</summary><div class="tv-fila"><span>${esc(s.teclas?.error || 'Elige primero la carpeta del juego.')}</span></div></details>`
  const sel = (k: keyof Bindings, ops: [string, string][]) => `<select data-tecla="${k}">${opcionesSelect(String(b[k]), ops)}</select>`
  const sino: [string, string][] = [['true', 'Sí'], ['false', 'No']]
  return `<details class="tv-grupo"><summary>Teclado y ratón</summary>
    <label class="tv-fila"><span>Iconos de botones</span>${sel('prompts', [['auto', 'Automático'], ['keys', 'Teclado'], ['xbox', 'Xbox'], ['playstation', 'PlayStation']])}</label>
    <label class="tv-fila"><span>Sensibilidad del ratón</span><input type="range" data-tecla-num="aimSensitivity" min="0.0001" max="0.01" step="0.0001" value="${b.aimSensitivity}"></label>
    <label class="tv-fila"><span>Puntería 1:1 con ratón</span>${sel('nativeAim', sino)}</label>
    <label class="tv-fila"><span>Invertir eje Y</span>${sel('invertY', [['false', 'No'], ['true', 'Sí']])}</label>
    <label class="tv-fila"><span>Correr</span>${sel('sprintMode', [['click', 'Pulsar'], ['hold', 'Mantener'], ['tap', 'Toques'], ['holda', 'Mantener (alt.)']])}</label>
    <label class="tv-fila"><span>Conducir con teclado</span>${sel('keyboardDriving', sino)}</label>
    <label class="tv-fila"><span>Rueda cambia de arma</span>${sel('wheelWeaponSwitch', sino)}</label>
    <div class="tv-fila"><span>Asignar teclas</span><button id="tv-teclas-avanzado">Cambiar teclas</button></div>
  </details>`
}

async function cargarTeclas(): Promise<void> {
  if (!s.config.paths.gameDir) return
  const { bindings, gameDir, dataDir } = s.config.paths
  try { s.teclas = await invoke<BindingsPayload>('load_bindings', { bindingsPath: bindings, gameDir, dataDir }) } catch (e) { s.teclas = { source: { path: '', digest: null }, bindings: null, error: String(e) } }
}

async function guardarTeclas(): Promise<void> {
  if (!s.teclas?.bindings) return
  const { bindings, gameDir, dataDir } = s.config.paths
  const r = await invoke<BindingsPayload>('save_bindings', { bindingsPath: bindings, gameDir, dataDir, expected: s.teclas.source, bindings: s.teclas.bindings })
  s.teclas = r
  if (r.source.path && s.config.paths.bindings !== r.source.path) { s.config.paths.bindings = r.source.path; await guardarConfig() }
}

// Busca GTA VI en todos los discos para que el jugador no tenga que elegir nada.
async function buscarJuego(): Promise<boolean> {
  const nombres = ['Grand Theft Auto VI', 'GTA VI', 'GTA 6', 'GTAVI', 'GTA6', 'Games\\Grand Theft Auto VI', 'Juegos\\Grand Theft Auto VI']
  for (const letra of 'CDEFGHIJKLMNOPQRSTUVWXYZ') {
    for (const n of nombres) {
      try {
        const [carpeta] = await invoke<[string, string]>('resolve_game_path', { path: `${letra}:\\${n}` })
        s.config.paths.gameDir = carpeta
        await guardarConfig()
        return true
      } catch { /* no está aquí */ }
    }
  }
  return false
}

// El perfil sale de los propios ajustes (igual en el lanzador y en F1, sin nada guardado aparte):
// todo en valores de consola = Xbox (Series X o S según la consola); cualquier otra cosa = PC.
// Perfil elegido por el jugador (se guarda): con Xbox los grupos empiezan en los valores de
// consola pero se pueden tocar sin que el perfil pase a PC.
function perfilGuardado(): string | null {
  try { return localStorage.getItem('tv67.perfil') } catch { return null }
}
function guardarPerfil(id: string): void {
  try { localStorage.setItem('tv67.perfil', id) } catch { /* sin almacenamiento: se deduce */ }
}
function presetActual(): string {
  const g = perfilGuardado()
  if (g === 'pc' || g === 'series-x' || g === 'series-s') return g
  const consola = gruposGraf.every(gr => nivelDeGrupo(gr) === 'default')
  if (!consola) return 'pc'
  return s.config.launch.console === 'series-s' ? 'series-s' : 'series-x'
}
const esPc = () => presetActual() === 'pc'
// Nitidez: también se pueden tocar con perfil Xbox (no forman parte de los grupos de calidad).
const LIBRES_XBOX = new Set(['texture_detail', 'tex_lod_scale_global', 'tex_lod_scale_lod', 'water_reflection_ssr', 'tex_lod_scale_hd'])
const DETALLE_PC = new Set(['draw_scale', 'crowd_density', 'traffic_density', 'texture_detail', 'tessellation', 'shadow_soft_shadows', 'shadow_grass_shadows', 'pom_quality', 'subsurface_scatter_quality', 'particle_quality', 'mirror_quality', 'depth_of_field', 'motion_blur', 'vignette', 'heat_haze', 'tex_lod_scale_global', 'tex_lod_scale_lod', 'imposter_quality', 'water_quality', 'water_reflection_ssr', 'water_tessellation_quality', 'tex_lod_scale_hd'])
// Solo en el perfil PC: un nivel para todo (Ultra, Alto, Medio, Bajo); luego cada grupo se puede afinar.
function nivelPc(): string {
  const ns = gruposGraf.map(nivelDeGrupo)
  return niveles.find(n => ns.every(x => x === n)) ?? 'mixto'
}
function filaCalidadPc(): string {
  if (!esPc()) return ''
  const ops: [string, string][] = niveles.slice().reverse().map(n => [n, ingles ? n[0].toUpperCase() + n.slice(1) : texto(n)])
  const v = nivelPc()
  const lista = v === 'mixto' ? [['mixto', ingles ? 'Custom' : 'Personalizado'] as [string, string], ...ops] : ops
  return `<label class="tv-fila tv-preset"><span>${trad('Calidad PC')}</span><select id="tv-calidad-pc">${opcionesSelect(v, lista)}</select></label>`
}
function aplicarCalidadPc(n: string): void {
  if (!niveles.includes(n as Nivel)) return
  const cambios: Values = {}
  for (const g of gruposGraf) Object.assign(cambios, cambiosDeGrupo(g, n as Nivel))
  void guardarAjustes(cambios).then(() => pintar()).catch(e => aviso(String(e), true))
}

function pintarF1(): void {
  const app = document.getElementById('app')!
  const tabs: [Pestana, string][] = [['graficos', trad('Gráficos')], ['teclado', trad('Teclado y ratón')], ['trucos', trad('Trucos')]]
  if (!tabs.some(([id]) => id === s.pestana)) s.pestana = 'graficos'
  app.innerHTML = `<div class="tv-f1-velo"></div>
  <aside class="tv-cajon tv-f1">
    <div class="tv-cajon-cab"><b>TodoVice 67 · ${trad('Opciones')}</b><button id="tv-f1-cerrar" aria-label="${trad('Cerrar (F1 / Esc)')}">✕</button></div>
    <label class="tv-fila tv-preset"><span>${trad('Perfil base')}</span>
      <select id="tv-preset">${opcionesSelect(presetActual(), [...presets.map(p => [p.id, trad(p.nombre)] as [string, string])])}</select></label>${filaCalidadPc()}
    <nav class="tv-pestanas">${tabs.map(([id, n]) => `<button data-pestana="${id}" class="${s.pestana === id ? 'activa' : ''}">${n}</button>`).join('')}</nav>
    <div class="tv-cajon-cuerpo">
      ${gruposF1.filter(g => g.pestana === s.pestana).map(g => `<details class="tv-grupo" open><summary>${esc(trad(g.titulo))}</summary>${g.filas.map(filaHtml).join('')}</details>`).join('')}
      ${s.pestana === 'trucos' ? trucosHtml() : ''}
      ${s.pestana === 'teclado' ? tecladoHtml().replace('<details class="tv-grupo">', '<details class="tv-grupo" open>') : ''}
    </div>
    <button class="tv-f1-salir" id="tv-f1-salir">${s.salirPendiente ? trad('Pulsa otra vez para salir del juego') : trad('Salir del juego')}</button>
    <div class="tv-f1-pie">${trad('Se aplica al momento')} · F1 / Esc · ${trad('Mando')}: ✚ ${trad('mover')} · LB/RB ${trad('pestañas')} · B ${trad('cerrar')}</div>
  </aside>
  <div class="tv-aviso" id="tv-aviso" hidden></div>`
  const cerrar = () => void invoke('menu_f1', { visible: false })
  $('tv-f1-cerrar')!.onclick = cerrar
  document.querySelector<HTMLElement>('.tv-f1-velo')!.onclick = cerrar
  $<HTMLSelectElement>('tv-preset')!.onchange = e => aplicarPreset((e.target as HTMLSelectElement).value)
  { const c = $<HTMLSelectElement>('tv-calidad-pc'); if (c) c.onchange = () => aplicarCalidadPc(c.value) }
  for (const b of document.querySelectorAll<HTMLButtonElement>('[data-pestana]')) b.onclick = () => { s.pestana = b.dataset.pestana as Pestana; pintarF1() }
  $('tv-f1-salir')!.onclick = salirDelJuego
  conectarTrucos()
  conectarFilas()
  marcarFoco()
}

// ---- Trucos (F1): el lanzador escribe órdenes en %TEMP%\\TodoVice67-trucos.txt y el núcleo las lee.
// En pruebas: aún no están conectadas a las funciones del juego (falta localizarlas con Ghidra).
const vehiculosTruco: [string, string][] = [['emerus', 'Emerus'], ['thrax', 'Thrax'], ['zorrusso', 'Zorrusso'], ['banshee', 'Banshee'], ['carbonizzare', 'Carbonizzare'], ['comet7', 'Comet'], ['furia', 'Furia'], ['tempesta', 'Tempesta'], ['dominator', 'Dominator'], ['carbonrs', 'Carbon RS (moto)']]
let trucoInvencible = '0'
let trucoVehiculo = 'emerus'
function trucosHtml(): string {
  return `<details class="tv-grupo tv-trucos" open><summary>${trad('Trucos')}</summary>
    <div class="tv-f1-pie">${trad('Trucos con ViceMenu (F4 abre su menú completo).')}</div>
    <label class="tv-fila"><span>${trad('Invencible')}</span><select id="tv-t-invencible">${opcionesSelect(trucoInvencible, [['0', trad('No')], ['1', trad('Sí')]])}</select></label>
    <div class="tv-fila"><span>${trad('Dinero +250.000')}</span><button data-truco="dinero=250000">${trad('Dar')}</button></div>
    <div class="tv-fila"><span>${trad('Todas las armas')}</span><button data-truco="armas=todas">${trad('Dar')}</button></div>
    <label class="tv-fila"><span>${trad('Vehículo delante')}</span><select id="tv-t-vehiculo">${opcionesSelect(trucoVehiculo, vehiculosTruco)}</select></label>
    <div class="tv-fila"><span></span><button id="tv-t-crear">${trad('Crear')}</button></div>
  </details>`
}
function enviarTruco(cmd: string): void {
  void invoke('enviar_truco', { cmd }).then(() => aviso(trad('Truco enviado: ') + cmd)).catch(e => aviso(String(e), true))
}
function conectarTrucos(): void {
  const inv = $<HTMLSelectElement>('tv-t-invencible')
  if (!inv) return
  inv.onchange = () => { trucoInvencible = inv.value; enviarTruco(`invencible=${inv.value}`) }
  const veh = $<HTMLSelectElement>('tv-t-vehiculo')!
  veh.onchange = () => { trucoVehiculo = veh.value }
  for (const b of document.querySelectorAll<HTMLButtonElement>('[data-truco]')) b.onclick = () => enviarTruco(b.dataset.truco!)
  $('tv-t-crear')!.onclick = () => enviarTruco(`vehiculo=${veh.value}`)
}

// Salir del juego desde F1: hay que confirmarlo pulsando otra vez (en 4 s).
function salirDelJuego(): void {
  if (!s.salirPendiente) {
    s.salirPendiente = true; pintarF1()
    window.setTimeout(() => { if (s.salirPendiente) { s.salirPendiente = false; pintarF1() } }, 4000)
    return
  }
  s.salirPendiente = false
  void invoke('stop_process').finally(() => void invoke('menu_f1', { visible: false }))
}

// ---- Mando en F1: cruceta/stick para moverse y cambiar valores, LB/RB y LT/RT para las pestañas, A aceptar, B cerrar.
function enfocables(): HTMLElement[] {
  return [...document.querySelectorAll<HTMLElement>('#tv-preset, #tv-calidad-pc, .tv-cajon-cuerpo select, .tv-cajon-cuerpo input[type=range], .tv-trucos button, #tv-f1-salir')]
}
function marcarFoco(): void {
  const lista = enfocables()
  if (!lista.length) return
  s.foco = Math.max(0, Math.min(s.foco, lista.length - 1))
  for (const e of lista) e.closest('.tv-fila, .tv-f1-salir')?.classList.remove('tv-foco')
  const el = lista[s.foco]
  el.closest('.tv-fila, .tv-f1-salir')?.classList.add('tv-foco')
  el.scrollIntoView({ block: 'nearest' })
}
function cambiarPestana(paso: number): void {
  const ids: Pestana[] = ['graficos', 'teclado', 'trucos']
  const i = Math.max(0, ids.indexOf(s.pestana))
  s.pestana = ids[(i + paso + ids.length) % ids.length]; s.foco = 0; pintarF1()
}
function moverValor(paso: number): void {
  const el = enfocables()[s.foco]
  if (el instanceof HTMLInputElement && el.type === 'range') {
    const v = Math.max(Number(el.min), Math.min(Number(el.max), Number(el.value) + paso))
    if (String(v) !== el.value) { el.value = String(v); el.dispatchEvent(new Event('input')); el.dispatchEvent(new Event('change')) }
    return
  }
  if (!(el instanceof HTMLSelectElement)) return
  const n = el.options.length
  el.selectedIndex = (el.selectedIndex + paso + n) % n
  el.dispatchEvent(new Event('change', { bubbles: true }))
}
function vigilarMando(): void {
  const antes: Record<string, number> = {}
  const pulsado = (clave: string, ahora: boolean, repetir = false): boolean => {
    const t = performance.now(), desde = antes[clave] ?? 0
    if (!ahora) { delete antes[clave]; return false }
    if (!desde) { antes[clave] = t; return true }
    if (repetir && t - desde > 380) { antes[clave] = t - 240; return true }
    return false
  }
  const paso = (): void => {
    const pad = [...(navigator.getGamepads?.() ?? [])].find(p => p && p.connected)
    if (pad && document.hasFocus()) {
      const b = (i: number) => !!pad.buttons[i]?.pressed
      const ax = pad.axes[0] ?? 0, ay = pad.axes[1] ?? 0
      if (pulsado('arriba', b(12) || ay < -0.6, true)) { s.foco--; marcarFoco() }
      if (pulsado('abajo', b(13) || ay > 0.6, true)) { s.foco++; marcarFoco() }
      if (pulsado('izq', b(14) || ax < -0.6, true)) moverValor(-1)
      if (pulsado('der', b(15) || ax > 0.6, true)) moverValor(1)
      if (pulsado('lb', b(4) || b(6))) cambiarPestana(-1)
      if (pulsado('rb', b(5) || b(7))) cambiarPestana(1)
      if (pulsado('a', b(0))) { const el = enfocables()[s.foco]; if (el instanceof HTMLSelectElement) moverValor(1); else el?.click() }
      if (pulsado('b', b(1))) void invoke('menu_f1', { visible: false })
    }
    requestAnimationFrame(paso)
  }
  requestAnimationFrame(paso)
}

function pintar(): void {
  if (modoF1) { pintarF1(); return }
  // Al repintar (p. ej. tras cambiar un ajuste) las opciones siguen abiertas donde estaban.
  const cajonAntes = document.getElementById('tv-cajon')
  const seguirAbierto = !!cajonAntes && !cajonAntes.hidden
  const scrollAntes = document.querySelector<HTMLElement>('#tv-cajon .tv-cajon-cuerpo')?.scrollTop ?? 0
  const abiertosAntes = [...document.querySelectorAll<HTMLDetailsElement>('#tv-cajon details.tv-grupo')].map(d => d.open)
  if (seguirAbierto) queueMicrotask(() => {
    const c = document.getElementById('tv-cajon')
    if (!c) return
    c.hidden = false
    document.getElementById('tv-opciones')?.setAttribute('aria-expanded', 'true')
    const ds = [...c.querySelectorAll<HTMLDetailsElement>('details.tv-grupo')]
    if (ds.length === abiertosAntes.length) ds.forEach((d, i) => { d.open = abiertosAntes[i] })
    const cuerpo = c.querySelector<HTMLElement>('.tv-cajon-cuerpo')
    if (cuerpo) cuerpo.scrollTop = scrollAntes
  })
  const app = document.getElementById('app')!
  const listo = !!s.config.paths.gameDir
  const enMarcha = !!s.proceso?.active
  app.innerHTML = `
  <header class="tv-barra" data-tauri-drag-region>
    <button class="tv-f2" id="tv-f2" title="Cambia entre pantalla completa y ventana">F2 · ${pantallaCompleta ? 'Modo ventana' : 'Pantalla completa'}</button>
    <span class="tv-version" data-tauri-drag-region>TodoVice 67 · v${esc((s.boot?.appVersion ?? '').replace(/\.0$/, ''))}</span>
    <button class="tv-act-boton" id="tv-act-buscar">${s.actualizacion?.updateAvailable ? '⬆ Actualizar' : 'Buscar actualizaciones'}</button>
    <button class="tv-ventana" id="tv-min" aria-label="Minimizar">—</button>
    <button class="tv-ventana tv-cerrar" id="tv-cerrar" aria-label="Cerrar">✕</button>
  </header>
  ${s.actualizacion?.updateAvailable ? `<div class="tv-act-aviso" id="tv-act-aviso">
    <div><b>¡Nueva versión ${esc(s.actualizacion.latestVersion)} disponible!</b>
    <span>${s.progresoAct ? esc(progresoTexto()) : 'Tienes la ' + esc(s.actualizacion.currentVersion) + '. Se descarga de nuestro repositorio y tus ajustes se conservan.'}</span></div>
    <button id="tv-act-instalar" ${s.progresoAct ? 'disabled' : ''}>${s.progresoAct ? 'Actualizando…' : 'Actualizar ahora'}</button>
    <button class="tv-act-cerrar" id="tv-act-cerrar" aria-label="Más tarde">✕</button></div>` : ''}
  <section class="tv-panel">
    <div class="tv-jugar-caja"><button class="tv-jugar" id="tv-jugar" ${enMarcha ? 'disabled' : ''}>${enMarcha ? (s.proceso?.kind === 'shaders' ? 'PREPARANDO…' : 'EN JUEGO') : 'JUGAR'}</button></div>
    ${enMarcha ? '<button class="tv-parar" id="tv-parar">Detener</button>' : ''}
    <label class="tv-fila tv-preset"><span>Perfil base</span>
      <select id="tv-preset">${opcionesSelect(presetActual(), [...presets.map(p => [p.id, p.nombre] as [string, string])])}</select></label>${filaCalidadPc()}
    <button class="tv-desplegar" id="tv-opciones" aria-expanded="false">Opciones <span>▾</span></button>
    <div class="tv-shaders" id="tv-shaders" hidden>
      <canvas class="tv-reloj" id="tv-reloj"></canvas>
      <div class="tv-shaders-txt"><b id="tv-sh-titulo">Preparando shaders</b><span id="tv-sh-detalle"></span>
        <div class="tv-pista"><div class="tv-relleno" id="tv-sh-relleno"></div></div></div>
    </div>
    <div class="tv-aviso" id="tv-aviso" hidden></div>
  </section>
  <aside class="tv-cajon" id="tv-cajon" hidden>
    <div class="tv-cajon-cab"><b>Opciones</b><button id="tv-cajon-cerrar" aria-label="Cerrar">✕</button></div>
    <nav class="tv-pestanas">${([['graficos', 'Gráficos'], ['pantalla', 'Pantalla'], ['teclado', 'Teclado y ratón'], ['juego', 'Juego']] as [Pestana, string][])
      .map(([id, n]) => `<button data-pestana="${id}" class="${s.pestana === id ? 'activa' : ''}">${n}</button>`).join('')}</nav>
    <div class="tv-cajon-cuerpo">
      ${s.pestana === 'juego' ? `<details class="tv-grupo" open><summary>Juego y componentes</summary>
        <div class="tv-fila tv-ruta"><span>Carpeta del juego</span><code>${esc(s.config.paths.gameDir || 'Sin elegir')}</code>
          <button id="tv-carpeta">${listo ? 'Cambiar' : 'Elegir'}</button></div>
        <div class="tv-fila"><span>Componentes (DLSS, FSR, XeSS…)</span>
          <button id="tv-componentes">${s.componentesFaltan ? `Faltan ${s.componentesFaltan}: instalar` : 'Todo instalado ✓'}</button></div>
        <div class="tv-fila"><span>Shaders</span><button id="tv-preparar">Preparar ahora</button></div>
      </details>` : ''}
      ${grupos.filter(g => (g.pestana ?? 'avanzado') === s.pestana).map((g, i) => `<details class="tv-grupo"${s.pestana === 'graficos' || i === 0 ? ' open' : ''}><summary>${esc(g.titulo)}</summary>${g.filas.map(filaHtml).join('')}</details>`).join('')}
      ${s.pestana === 'teclado' ? tecladoHtml().replace('<details class="tv-grupo">', '<details class="tv-grupo" open>') : ''}
      ${s.pestana === 'juego' ? `<details class="tv-grupo"><summary>Partidas</summary>
        <div class="tv-fila"><span>Carpeta de las partidas</span><button id="tv-partidas">Abrir carpeta</button></div>
        <div class="tv-fila"><span>Copia de seguridad</span><button id="tv-copia">Hacer copia ahora</button></div>
      </details>` : ''}
    </div>
  </aside>`
  conectar()
  pintarShaders()
  aviso(s.aviso)
}

let pararReloj: (() => void) | undefined
let relojDe: HTMLCanvasElement | undefined
let pantallaCompleta = true

async function alternarPantalla(): Promise<void> {
  const v = getCurrentWindow()
  pantallaCompleta = !(await v.isFullscreen())
  await v.setFullscreen(pantallaCompleta)
  const b = $('tv-f2'); if (b) b.textContent = 'F2 · ' + (pantallaCompleta ? 'Modo ventana' : 'Pantalla completa')
}

function pintarShaders(): void {
  const caja = $('tv-shaders')
  if (!caja) return
  const activo = !!(s.proceso?.active && (s.proceso.kind === 'shaders' || s.abriendo))
  caja.hidden = !activo
  const lienzo = $<HTMLCanvasElement>('tv-reloj')
  if (activo && lienzo && relojDe !== lienzo) { pararReloj?.(); pararReloj = relojDeArena(lienzo); relojDe = lienzo }
  if (!activo) { pararReloj?.(); pararReloj = undefined; relojDe = undefined; return }
  if (s.proceso?.kind === 'play') {
    $('tv-sh-titulo')!.textContent = 'Abriendo GTA VI…'
    $('tv-sh-detalle')!.textContent = 'Cargando el juego y sus shaders'
    $('tv-sh-relleno')!.style.width = '100%'
    return
  }
  $('tv-sh-titulo')!.textContent = 'Preparando shaders'
  const { done, total } = s.shaders
  const pct = done != null && total ? Math.min(100, Math.floor(done * 100 / total)) : 0
  $('tv-sh-relleno')!.style.width = pct + '%'
  $('tv-sh-detalle')!.textContent = total ? `${pct}% · ${done!.toLocaleString('es')} / ${total.toLocaleString('es')}` : (s.proceso?.message || 'Empezando…')
}

function progresoTexto(): string {
  const p = s.progresoAct!
  return p.total ? `${p.message} · ${Math.floor(p.bytes * 100 / p.total)}%` : p.message
}

async function buscarActualizacion(avisar: boolean): Promise<void> {
  try {
    s.actualizacion = await invoke<UpdateInfo>('check_update')
    if (avisar && !s.actualizacion.updateAvailable) aviso('Tienes la última versión (' + s.actualizacion.currentVersion + ').')
    pintar()
  } catch (e) { if (avisar) aviso('No se pudo comprobar: ' + String(e), true) }
}

async function instalarActualizacion(): Promise<void> {
  if (s.proceso?.active) { aviso('Cierra el juego antes de actualizar.', true); return }
  const inicio = 'Empezando…'
  s.progresoAct = { stage: 'checking', message: inicio, bytes: 0, total: null }
  pintar()
  try {
    // Descarga el zip de la release de todojuegos67-bot/todovice67, lo comprueba y reinicia el lanzador.
    await invoke<UpdateInfo>('install_update', { larpExe: s.config.paths.larpExe, version: null })
  } catch (e) { s.progresoAct = undefined; aviso(String(e), true); pintar() }
}

// Lee del registro del juego lo que enseña el panel F8 y se lo manda.
const modosDlss: Record<string, string> = { '0': 'Rendimiento', '1': 'Equilibrado', '2': 'Calidad', '3': 'Ultra rendimiento', '4': 'Ultra calidad', '5': 'DLAA' }
function leerMetricas(texto: string): boolean {
  const m = s.metricas
  let cambio = false
  const f = /([0-9.]+) fps, ([0-9.]+) ms\/frame/.exec(texto)
  if (f && !m.picos) { m.fps = Number(f[1]); m.ms = Number(f[2]); cambio = true }
  // Frametime de cada segundo (media y pico), como en Demon's Souls.
  const ft = /\[fps\] (\d+) frames: mean ([0-9.]+) ms, max ([0-9.]+) ms/.exec(texto)
  if (ft) { m.ms = Number(ft[2]); m.picos = Number(ft[3]); m.fps = m.ms > 0 ? 1000 / m.ms : 0; m.muestra = (m.muestra ?? 0) + 1; cambio = true }
  // Frame generation: cuántos fotogramas inventa por cada fotograma real del juego.
  const g = /frame generation: on, (\d+) generated to each frame/.exec(texto)
  if (g) { m.generados = Number(g[1]); cambio = true }
  if (/frame generation: off|frame generation is off for the rest/.test(texto)) { m.generados = 0; cambio = true }
  const d = /DLSS: feature made render=(\d+)x(\d+) output=(\d+)x(\d+) perf_quality=(\d)(?: preset="(\w)")?/.exec(texto)
  if (d) {
    m.reescalador = 'DLSS'; m.render = `${d[1]}x${d[2]}`; m.salida = `${d[3]}x${d[4]}`; m.modo = modosDlss[d[5]] ?? ''
    m.modelo = d[6] ? `${d[6]} (Transformer, DLSS 4)` : ''; cambio = true
  }
  // FSR / XeSS: resolución interna y final del contexto del reescalador.
  const fr = /FidelityFX context upscaler="\w+".*?max_render=(\d+)x(\d+) max_upscale=(\d+)x(\d+)/.exec(texto)
  if (fr && !d) { m.render = `${fr[1]}x${fr[2]}`; m.salida = `${fr[3]}x${fr[4]}`; cambio = true }
  const u = /the title made its FidelityFX context upscaler="(\w+)"/.exec(texto)
  if (u && !d) { m.reescalador = u[1] === 'FSR' ? (m.fsrVersion ? 'FSR ' + m.fsrVersion : 'FSR') : u[1]; cambio = true }
  // La versión de FSR que corre de verdad (3.1 oficial, o 4.0 con nuestra compilación).
  const fv = /FSR: the title's upscaler context made .*?runs="(\d+\.\d+)/.exec(texto)
  if (fv) { m.fsrVersion = fv[1]; if (m.reescalador.startsWith('FSR')) m.reescalador = 'FSR ' + fv[1]; cambio = true }
  // FSR elegido pero el runtime de AMD no lo carga: que se vea en F8, no un hueco.
  if (/FidelityFX runtime offers no upscaler/.test(texto)) { m.fallo = 'FSR (no carga)'; cambio = true }
  return cambio
}

const modosAjuste: Record<string, string> = { native: 'Nativa (AA)', dlaa: 'DLAA', ultra_quality: 'Ultra calidad', quality: 'Calidad', balanced: 'Equilibrado', performance: 'Rendimiento', ultra_performance: 'Ultra rendimiento' }
function estadoMetricas(): EstadoJuego {
  const fg = valor('frame_generation')
  const gen = valor('frame_generator')
  s.metricas.fg = fg !== 'default' && fg !== 'off' ? `${gen === 'fsr' ? 'AMD FSR' : gen === 'xess' ? 'Intel XeSS' : 'DLSS'} ${fg}` : ''
  // Lo que se pidió en los ajustes, mientras el log no diga lo que corre de verdad.
  const up = valor('upscaler'); const md = valor('upscaler_mode')
  if (!s.metricas.reescalador) s.metricas.reescalador = s.metricas.fallo || (up === 'dlss' ? 'DLSS' : up === 'fsr' ? 'FSR' : up === 'xess' ? 'XeSS' : '')
  if (!s.metricas.modo && md && md !== 'default') s.metricas.modo = modosAjuste[md] ?? md
  if (!s.metricas.salida && s.config.launch.resolution) s.metricas.salida = String(s.config.launch.resolution)
  s.metricas.perfil = esPc() ? 'Perfil PC' : s.config.launch.console === 'series-x' ? 'Perfil Xbox Series X' : 'Perfil Xbox Series S'
  return s.metricas
}

async function guardarConfig(): Promise<void> {
  await invoke('save_config', { config: s.config })
}

async function guardarAjustes(cambios: Values): Promise<void> {
  s.valores = await invoke<Values>('save_settings', { dataDir: s.config.paths.dataDir, changes: cambios })
}

const tituloDialogo = 'Carpeta de GTA VI (la que tiene _game o game_scarlett_master.exe)'
async function elegirCarpeta(): Promise<boolean> {
  const elegida = await abrirDialogo({ directory: true, title: tituloDialogo })
  if (typeof elegida !== 'string') return false
  try {
    const [carpeta] = await invoke<[string, string]>('resolve_game_path', { path: elegida })
    s.config.paths.gameDir = carpeta
    await guardarConfig()
    aviso('Juego encontrado: ' + carpeta)
    await cargarTeclas()
    pintar()
    return true
  } catch (e) {
    aviso(String(e).includes('game_scarlett_master') ? 'Ahí no está el juego. Elige la carpeta de GTA VI (o su subcarpeta _game).' : String(e), true)
    return false
  }
}

async function comprobarComponentes(instalar: boolean): Promise<void> {
  if (!s.config.paths.larpExe) return
  try {
    aviso(instalar ? 'Descargando componentes…' : '')
    const lista = await invoke<{ id: string; status: string }[]>(instalar ? 'install_runtimes' : 'runtime_status',
      instalar ? { larpExe: s.config.paths.larpExe, id: null } : { larpExe: s.config.paths.larpExe })
    // Los experimentales de DLSS 5 (renderizado neuronal) no cuentan: no hacen falta para jugar.
    const opcionales = ['dlss-nr', 'dlss-nr-compat']
    s.componentesFaltan = lista.filter(p => String(p.status).toLowerCase() === 'missing' && !opcionales.includes(p.id)).length
    if (instalar) aviso('Componentes instalados.')
    const b = $('tv-componentes')
    if (b) b.textContent = s.componentesFaltan ? `Faltan ${s.componentesFaltan}: instalar` : 'Todo instalado ✓'
  } catch (e) { aviso(String(e), true) }
}

async function arrancar(tipo: 'play' | 'shaders'): Promise<void> {
  if (!s.config.paths.gameDir && !(await elegirCarpeta())) return
  if (tipo === 'play' && !preparado()) { s.jugarTrasShaders = true; tipo = 'shaders' }
  if (tipo === 'shaders') s.shaders = new ShaderStats()
  aviso('')
  try {
    await invoke('start_process', { config: s.config, kind: tipo, changes: {} })
  } catch (e) { s.jugarTrasShaders = false; aviso(String(e), true) }
}

// Lo que pone un grupo a un nivel (solo valores que el ajuste admite).
function cambiosDeGrupo(g: GrupoGrafico, n: Nivel): Values {
  const cambios: Values = {}
  const vale = (k: string, v: string) => v === 'default' || (s.defs.get(k)?.choices.includes(v) ?? false)
  // El primer ajuste de cada grupo (el que se ve) sigue el nivel siempre. Los ocultos solo en Ultra
  // (todo al máximo) y en Medio/Bajo (para ahorrar); en Alto se quedan como los pone el juego:
  // ponerlos todos en Alto bajó de ~40 a ~33 FPS en tu partida (log del 16/12 03:39).
  const ocultosAlJuego = n === 'high'
  g.calidades.forEach((k, i) => {
    if (i > 0 && ocultosAlJuego) cambios[k] = 'default'
    else if (vale(k, n)) cambios[k] = n
  })
  const numeros = Object.entries(g.numeros ?? {})
  numeros.forEach(([k, por], i) => {
    const principal = g.calidades.length === 0 ? i === 0 || k.endsWith('_density') : false
    if (ocultosAlJuego && !principal && !/lod/.test(k)) cambios[k] = 'default'
    else if (vale(k, por[n])) cambios[k] = por[n]
  })
  return cambios
}
// Nivel que tiene ahora un grupo: el de su primer ajuste de calidad (o de su primer número).
// Todo el grupo como lo pone el juego en la consola elegida.
function comoConsola(g: GrupoGrafico): Values {
  const cambios: Values = {}
  for (const k of [...g.calidades, ...Object.keys(g.numeros ?? {})]) cambios[k] = 'default'
  return cambios
}

function nivelDeGrupo(g: GrupoGrafico): string {
  if (g.calidades.length) { const v = valor(g.calidades[0]); return niveles.includes(v as Nivel) ? v : 'default' }
  const [k, por] = Object.entries(g.numeros ?? {})[0] ?? []
  if (!k) return 'default'
  const v = valor(k)
  return niveles.find(n => por[n] === v) ?? 'default'
}

function aplicarPreset(id: string): void {
  const p = presets.find(x => x.id === id)
  if (!p || !p.nivel) return
  // Ultra va encima de la consola que haya elegida (Series X o S); los presets de consola la cambian.
  if (p.consola) s.config.launch.console = p.consola
  guardarPerfil(p.id)
  const cambios: Values = { motion_blur: 'off', depth_of_field: 'off' }
  for (const g of gruposGraf) Object.assign(cambios, p.nivel === 'default' ? comoConsola(g) : cambiosDeGrupo(g, p.nivel as Nivel))
  void Promise.all([guardarConfig(), guardarAjustes(cambios)]).then(() => { aviso(trad('Perfil base') + ' ' + trad(p.nombre) + ' ' + trad('aplicado') + '.'); pintar() })
    .catch(e => aviso(String(e), true))
}

function conectarFilas(): void {
  for (const sel of document.querySelectorAll<HTMLSelectElement>('select[data-grupo]')) {
    sel.onchange = () => {
      const g = gruposGraf.find(x => x.key === sel.dataset.grupo)
      if (!g || !(sel.value === 'default' || niveles.includes(sel.value as Nivel))) return
      void guardarAjustes(sel.value === 'default' ? comoConsola(g) : cambiosDeGrupo(g, sel.value as Nivel))
        .then(() => { const p = $<HTMLSelectElement>('tv-preset'); if (p) p.value = presetActual() })
        .catch(e => aviso(String(e), true))
    }
  }
  for (const r of document.querySelectorAll<HTMLInputElement>('input[data-ajuste-rango]')) {
    const ops = (r.dataset.ops ?? '').split('|')
    const etiqueta = () => { const v = ops[Number(r.value)]; const b = r.parentElement?.querySelector('.tv-desl-v'); if (b) b.textContent = v === 'off' ? (ingles ? 'Off' : 'Sin nitidez') : Math.round(Number(v) * 100) + ' %' }
    r.oninput = etiqueta
    r.onchange = () => { etiqueta(); void guardarAjustes({ [r.dataset.ajusteRango!]: ops[Number(r.value)] }).catch(e => aviso(String(e), true)) }
  }
  for (const sel of document.querySelectorAll<HTMLSelectElement>('select[data-ajuste]')) {
    sel.onchange = () => {
      const k = sel.dataset.ajuste!
      const cambios: Values = { [k]: sel.value }
      // Frame gen de AMD: Reflex no la sincroniza bien → Reflex apagado y Antilag Ultra encendido, solos.
      const gen = k === 'frame_generator' ? sel.value : valor('frame_generator')
      const fg = k === 'frame_generation' ? sel.value : valor('frame_generation')
      const amd = gen === 'fsr' && fg !== 'off'
      if (amd) cambios.reflex = 'off'
      if (amd && s.config.launch.fpsLimit === 0) { s.config.launch.fpsLimit = 1; void guardarConfig() }
      void guardarAjustes(cambios)
        .then(() => {
          if (amd) aviso('Frame gen de AMD: Reflex apagado y Antilag Ultra encendido.')
          const p = $<HTMLSelectElement>('tv-preset'); if (p) p.value = presetActual()
          if (amd) pintar()
        })
        .catch(e => aviso(String(e), true))
    }
  }
  for (const sel of document.querySelectorAll<HTMLSelectElement>('select[data-lanz]')) {
    sel.onchange = () => {
      const k = sel.dataset.lanz!
      if (k === 'antilagTv') {
        // Anti-lag: Reflex (NVIDIA) o nuestro Antilag Ultra (cualquier gráfica); nunca los dos.
        const ultra = sel.value === 'ultra'
        if (ultra) s.config.launch.fpsLimit = 1
        else if (s.config.launch.fpsLimit === 1) s.config.launch.fpsLimit = 0
        void Promise.all([guardarConfig(), guardarAjustes({ reflex: sel.value === 'reflex' ? 'on' : 'off' })])
          .then(() => pintar()).catch(e => aviso(String(e), true))
        return
      }
      const antes = (s.config.launch as unknown as Record<string, unknown>)[k]
      const v: unknown = k === 'mipBias' ? (sel.value === '' ? null : Number(sel.value))
        : typeof antes === 'boolean' ? sel.value === 'true' : typeof antes === 'number' ? Number(sel.value) : sel.value
      ;(s.config.launch as unknown as Record<string, unknown>)[k] = v
      void guardarConfig().then(() => { const p = $<HTMLSelectElement>('tv-preset'); if (p) p.value = presetActual() })
        .catch(e => aviso(String(e), true))
    }
  }  for (const sel of document.querySelectorAll<HTMLSelectElement>('select[data-tecla]')) {
    sel.onchange = () => {
      if (!s.teclas?.bindings) return
      const k = sel.dataset.tecla as keyof Bindings
      ;(s.teclas.bindings as unknown as Record<string, unknown>)[k] = sel.value === 'true' ? true : sel.value === 'false' ? false : sel.value
      void guardarTeclas().catch(e => aviso(String(e), true))
    }
  }
  for (const r of document.querySelectorAll<HTMLInputElement>('input[data-tecla-num]')) {
    r.onchange = () => {
      if (!s.teclas?.bindings) return
      ;(s.teclas.bindings as unknown as Record<string, unknown>)[r.dataset.teclaNum!] = Number(r.value)
      void guardarTeclas().catch(e => aviso(String(e), true))
    }
  }
}

function conectar(): void {
  $('tv-act-buscar')!.onclick = () => void (s.actualizacion?.updateAvailable ? instalarActualizacion() : buscarActualizacion(true))
  const ai = $('tv-act-instalar'); if (ai) ai.onclick = () => void instalarActualizacion()
  const ac = $('tv-act-cerrar'); if (ac) ac.onclick = () => $('tv-act-aviso')?.remove()
  $('tv-f2')!.onclick = () => void alternarPantalla()
  $('tv-min')!.onclick = () => void getCurrentWindow().minimize()
  $('tv-cerrar')!.onclick = () => void getCurrentWindow().close()
  $('tv-jugar')!.onclick = () => void arrancar('play')
  const parar = $('tv-parar'); if (parar) parar.onclick = () => { s.jugarTrasShaders = false; void invoke('stop_process') }
  $<HTMLSelectElement>('tv-preset')!.onchange = e => aplicarPreset((e.target as HTMLSelectElement).value)
  { const c = $<HTMLSelectElement>('tv-calidad-pc'); if (c) c.onchange = () => aplicarCalidadPc(c.value) }
  const cajon = $('tv-cajon')!, boton = $('tv-opciones')!
  boton.onclick = () => { cajon.hidden = !cajon.hidden; boton.setAttribute('aria-expanded', String(!cajon.hidden)) }
  $('tv-cajon-cerrar')!.onclick = () => { cajon.hidden = true; boton.setAttribute('aria-expanded', 'false') }
  if ($('tv-carpeta')) $('tv-carpeta')!.onclick = () => void elegirCarpeta().then(ok => { if (ok) $('tv-cajon')!.hidden = false })
  if ($('tv-componentes')) $('tv-componentes')!.onclick = () => void comprobarComponentes(true)
  if ($('tv-preparar')) $('tv-preparar')!.onclick = () => { s.jugarTrasShaders = false; void arrancar('shaders') }
  for (const b of document.querySelectorAll<HTMLButtonElement>('[data-pestana]')) {
    b.onclick = () => { s.pestana = b.dataset.pestana as Pestana; pintar(); $('tv-cajon')!.hidden = false; $('tv-opciones')?.setAttribute('aria-expanded', 'true') }
  }
  const abrirAvanzado = () => { try { localStorage.setItem('tv67.avanzado', '1') } catch { /* sesión */ } location.reload() }
  const ta = $('tv-teclas-avanzado'); if (ta) ta.onclick = abrirAvanzado
  if ($('tv-partidas')) $('tv-partidas')!.onclick = () => void invoke('open_saves_folder', { dataDir: s.config.paths.dataDir, backupId: null }).catch(e => aviso(String(e), true))
  if ($('tv-copia')) $('tv-copia')!.onclick = () => void invoke('backup_saves', { dataDir: s.config.paths.dataDir }).then(() => aviso('Copia de seguridad hecha.')).catch(e => aviso(String(e), true))
  conectarFilas()

}

async function iniciar(): Promise<void> {
  if (modoF1) {
    document.documentElement.classList.add('tv-modo-f1')
    window.addEventListener('keydown', e => { if (e.key === 'Escape') void invoke('menu_f1', { visible: false }) })
    vigilarMando()
  }
  if (!modoF1) document.body.classList.add('tv-inicio')
  window.setTimeout(() => document.body.classList.remove('tv-inicio'), 1600)
  const capa = document.createElement('div')
  if (modoF1) capa.hidden = true
  capa.className = 'tv-fondo'
  capa.innerHTML = `<canvas id="tv-lienzo"></canvas><div class="tv-particulas">${'<i></i>'.repeat(18)}</div><div class="tv-viñeta"></div>`
  document.body.prepend(capa)
  void fondoVivo(capa.querySelector('canvas')!, fondo, mascaras, mascaras2).then(ok => {
    if (!ok) capa.insertAdjacentHTML('afterbegin', `<img src="${fondo}" alt="">`)
  })
  if (!modoF1) void getCurrentWindow().setFullscreen(true).catch(() => { pantallaCompleta = false })
  window.addEventListener('keydown', e => { if (e.key === 'F2') { e.preventDefault(); void alternarPantalla() } })
  await listen<ProcessStatus>('process-status', ({ payload }) => {
    const antes = s.proceso
    s.proceso = payload
    void invoke('metricas_juego', { activo: payload.active && payload.kind === 'play' }).catch(() => {})
    if (payload.kind === 'play' && payload.active && !antes?.active) { s.abriendo = true; window.setTimeout(() => { s.abriendo = false; pintarShaders() }, 25000) }
    if (!payload.active) s.abriendo = false
    if (!payload.active && antes?.active) {
      if (payload.kind === 'shaders' && !payload.failed && !payload.cancelled) {
        marcarPreparado()
        if (s.jugarTrasShaders) { s.jugarTrasShaders = false; s.proceso = undefined; pintar(); void arrancar('play'); return }
      }
      if (payload.failed) aviso(payload.message || 'El juego se cerró con un error.', true)
    }
    pintar()
  })
  await listen<{ text: string }[]>('process-log', ({ payload }) => {
    let cambio = false
    let met = false
    for (const l of payload) { cambio = s.shaders.ingest(l.text) || cambio; met = leerMetricas(l.text) || met }
    if (cambio) pintarShaders()
    // Solo la ventana principal alimenta el panel F8: la del menú F1 también recibe el registro,
    // y si emitía su propio estado (empezado de cero al abrir F1) el panel saltaba entre los dos.
    if (met && !modoF1) void emit('metricas-estado', estadoMetricas())
  })
  await listen<UpdateProgress>('update-progress', ({ payload }) => {
    s.progresoAct = payload
    const t = document.querySelector('#tv-act-aviso span'); if (t) t.textContent = progresoTexto()
  })
  if (!modoF1) await listen('metricas-pide', () => void emit('metricas-estado', estadoMetricas()))
  s.boot = await invoke<Bootstrap>('bootstrap')
  s.config = s.boot.config
  // FSR 4 (nuestra compilación) o FSR 3.1 (el oficial de AMD): lo que hay de verdad junto al núcleo.
  try {
    const fsr4 = await invoke<boolean>('fsr4_listo', { larpExe: s.config.paths.larpExe })
    textos.fsr = fsr4 ? 'AMD FSR 4' : 'AMD FSR 3.1'
  } catch { /* sin datos: se queda "AMD FSR" */ }
  s.defs = new Map(s.boot.definitions.map(d => [d.key, d]))
  if (s.boot.startupStatus) s.proceso = s.boot.startupStatus
  try { s.valores = await invoke<Values>('load_settings', { dataDir: s.config.paths.dataDir }) } catch { s.valores = {} }
  // Valores por defecto de TodoVice 67 (una sola vez; luego manda lo que elija el jugador):
  // 60 FPS (el juego trae 30) y reescalado en Calidad (VODKA usaba Rendimiento: se veía borroso).
  // El aviso de compilar va abajo con barra verde y debe verse: se deshace el ocultado de la versión anterior (una vez).
  let banner = true
  try { banner = localStorage.getItem('tv67.banner') !== '1' } catch { /* sesión */ }
  if (banner) {
    if (s.config.launch.hidePipelineBanner) { s.config.launch.hidePipelineBanner = false; await guardarConfig().catch(() => {}) }
    try { localStorage.setItem('tv67.banner', '1') } catch { /* sesión */ }
  }
  let primeraVez = true
  try { primeraVez = localStorage.getItem('tv67.defectos') !== '1' } catch { /* sesión */ }
  // (2) Desenfoque de movimiento y profundidad de campo apagados por defecto (como en Demon's Souls): emborronan la imagen.
  let defectos2 = true
  try { defectos2 = localStorage.getItem('tv67.defectos2') !== '1' } catch { /* sesión */ }
  if (defectos2) {
    const c2: Values = {}
    if (valor('motion_blur') === 'default') c2.motion_blur = 'off'
    if (valor('depth_of_field') === 'default') c2.depth_of_field = 'off'
    if (Object.keys(c2).length) await guardarAjustes(c2).catch(() => {})
    try { localStorage.setItem('tv67.defectos2', '1') } catch { /* sesión */ }
  }
  // (3) Una vez: devuelve al valor del juego los ajustes que los grupos cambiaban en marcha y que
  // tumbaron el juego (tamaños de reflejos, muestras, distancias), y el perfil a Series X.
  let defectos3 = true
  try { defectos3 = localStorage.getItem('tv67.defectos3') !== '1' } catch { /* sesión */ }
  if (defectos3) {
    const quitar: Values = {}
    for (const k of ['water_reflection_res_x', 'water_reflection_res_y', 'ssro_sample_count', 'vehicle_hd_count', 'grass_lod', 'lod_scale'])
      if (s.defs.has(k)) quitar[k] = 'default'
    await guardarAjustes(quitar).catch(() => {})
    if (s.config.launch.console !== 'series-x') { s.config.launch.console = 'series-x'; await guardarConfig().catch(() => {}) }
    try { localStorage.setItem('tv67.defectos3', '1') } catch { /* sesión */ }
  }
  // Una vez: la hierba y los objetos lejanos vuelven al valor del juego (a 1,5 el juego se cerraba).
  if (!modoF1) {
    let hecho = false
    try { hecho = localStorage.getItem('tv67.defectos4') === '1' } catch { /* sesión */ }
    if (!hecho) {
      const quitar: Values = {}
      for (const k of ['grass_lod', 'lod_scale']) if (s.defs.has(k)) quitar[k] = 'default'
      await guardarAjustes(quitar).catch(() => {})
      try { localStorage.setItem('tv67.defectos4', '1') } catch { /* sesión */ }
    }
  }
  if (primeraVez) {
    const cambios: Values = {}
    if (valor('frame_rate') === 'default') cambios.frame_rate = '60'
    if (valor('upscaler_mode') === 'default') cambios.upscaler_mode = 'quality'
    if (Object.keys(cambios).length) await guardarAjustes(cambios).catch(() => {})
    try { localStorage.setItem('tv67.defectos', '1') } catch { /* sesión */ }
  }
  pintar()
  if (!modoF1 && !s.config.paths.gameDir) {
    aviso('Buscando GTA VI en tus discos…')
    if (await buscarJuego()) aviso('GTA VI encontrado en ' + s.config.paths.gameDir)
    else aviso('No encuentro GTA VI. Pulsa JUGAR y elige su carpeta.')
  }
  await cargarTeclas()
  pintar()
  void comprobarComponentes(false)
  if (!modoF1) window.setTimeout(() => void buscarActualizacion(false), 1500)
  invoke<Hardware>('hardware_info').then(h => { s.hardware = h }).catch(() => {})
}

void iniciar().catch(e => {
  document.getElementById('app')!.innerHTML = `<pre style="color:#fff;padding:20px">${esc(String(e))}</pre>`
})
