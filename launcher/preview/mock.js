// Vista previa en navegador SIN Tauri: solo para diseñar el lanzador. No se empaqueta.
import defs from './definitions.json'
const launch = { console:'series-s', resolution:'default', skipIntro:true, streamBudget:null, cardBudget:null, keptMipsMb:null,
  ultimateEdition:false, viceCityPack:false, dlssPreset:'default', dlssInt8:'off', rt:'hardware', mipBias:null, subrenderWorkers:0,
  lazyPipelines:false, prepareMode:'full', perfOverlay:false, hidePipelineBanner:false, autoMinimize:true, gameLanguage:'auto',
  ultrawide:false, disableNativeMods:false, allowTearing:true, vsync:false, asyncCompute:true, weatherFix:false, rainFix:false,
  gpuCrashDiagnostics:false, dsInput:'auto', dsTriggers:true, dsTriggerStrength:'strong', dsLightbar:'dynamic', dsHaptics:true,
  dstorageCacheGb:null, useMfgUnlocker:true, mfgUnlocker:'' }
const first = new URLSearchParams(location.search).has('first')
const config = { rememberWindowState:true, language:'es', theme:{ preset:'ember', colors:{} }, launch,
  paths: first ? { gameDir:'', larpExe:'', dataDir:'', cacheDir:'', bindings:'', shaderReplace:'', modsDir:'' }
    : { gameDir:'E:\\Grand Theft Auto VI\\_game', larpExe:'E:\\GTA VI\\vodka.exe', dataDir:'C:\\Users\\todoj\\AppData\\Local\\TodoVice67', cacheDir:'E:\\GTA VI\\cache', bindings:'', shaderReplace:'E:\\GTA VI\\shader-replace', modsDir:'' } }
const platform = { updateMode:'automatic', archive:'TodoVice67-win64.zip', profile:true, agility:true, shortcut:true, requiredChecks:[], actions:[],
  runtimeDir:'E:\\GTA VI', core:'vodka.exe', shaderDir:'E:\\GTA VI\\shader-replace', dataDir:'', cacheDir:'', logs:'', runnerChoices:[], defaultPins:{},
  pickers:[], prefixes:null, importPath:null, keyHints:[], messages:[] }
const settings = Object.fromEntries(defs.map(d => [d.key, 'default']))
const replies = {
  bootstrap: { platform, startupStatus:null, firstRun:first, appVersion:'0.7.5', systemLanguage:'es', config, configPath:'launcher-config.json',
    defaultLaunch:launch, singleKeyActions:[], definitions:defs, notice:null },
  hardware_info: { gpu:'NVIDIA GeForce RTX 5080', vendorId:0x10de, vramBytes:16*2**30, logicalCores:32, os:'Windows 11' },
  load_settings: settings, save_settings: settings, check_setup:'[]', inspect_game_dir:null,
  check_update: { currentVersion:'0.7.5', latestVersion:'0.7.6', updateAvailable:new URLSearchParams(location.search).has('act'), releaseName:'', releaseUrl:'', notes:'', assetUrl:null, assetSize:null, checksumsUrl:null },
  list_mods: { mods:[], vise:null }, load_bindings: { source:{path:'bindings.ini',digest:null}, error:null, bindings:{ enabled:true, sensitivity:0.1, nativeAim:true, aimSensitivity:0.003, invertY:false, menuMouse:true, prompts:'auto', keyboardDriving:true, vehicleAutoCenter:'auto', nativeActions:true, autoPadLayout:true, wheelWeaponSwitch:true, sprintMode:'hold', keys:{} } },
  resolve_game_path: ['E:\\Grand Theft Auto VI\\_game','E:\\Grand Theft Auto VI\\_game\\game_scarlett_master.exe'], save_config:null, metricas_muestra:{cpu:23,ramUsadaGb:21.4,ramTotalGb:64,commitUsadoGb:30.1,commitTotalGb:96,gpu:{uso:97,temperatura:64,relojMhz:2760,vramUsadaMb:13300,vramTotalMb:16303}}, runtime_status: [], current_saves: { slots:[] }, find_saves: [], list_save_backups: [],
}
let cb = 0
window.__TAURI_INTERNALS__ = {
  metadata: { currentWindow:{ label:'main' }, currentWebview:{ windowLabel:'main', label:'main' } },
  transformCallback: () => ++cb,
  unregisterCallback: () => {},
  convertFileSrc: p => p,
  invoke: async (cmd) => {
    if (cmd.startsWith('plugin:event|')) return 1
    if (cmd.startsWith('plugin:window|')) return cmd.includes('is_') ? false : null
    if (cmd in replies) return structuredClone(replies[cmd])
    console.warn('[mock] sin respuesta para', cmd); return null
  },
}
window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} }
