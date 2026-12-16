//! TodoVice 67: datos del panel de métricas (F8), como el de Demon's Souls.
//! GPU por nvidia-smi (lo mismo que leía metricas.ps1), CPU por los tiempos del sistema,
//! RAM y memoria virtual de Windows. La tecla F8 se vigila aquí y se avisa a las ventanas.

use serde::Serialize;

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Gpu {
    pub uso: u32,
    pub temperatura: u32,
    pub reloj_mhz: u32,
    pub vram_usada_mb: u64,
    pub vram_total_mb: u64,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Muestra {
    pub cpu: f64,
    pub ram_usada_gb: f64,
    pub ram_total_gb: f64,
    pub commit_usado_gb: f64,
    pub commit_total_gb: f64,
    pub gpu: Option<Gpu>,
}

#[cfg(windows)]
mod win {
    use super::{Gpu, Muestra};
    use std::os::windows::process::CommandExt;
    use std::sync::Mutex;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::GetSystemTimes;

    static ANTES: Mutex<(u64, u64)> = Mutex::new((0, 0));

    fn q(f: FILETIME) -> u64 {
        (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
    }

    fn cpu() -> f64 {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: tres FILETIME válidos.
        if unsafe { GetSystemTimes(Some(&mut idle as *mut _), Some(&mut kernel as *mut _), Some(&mut user as *mut _)) }.is_err() {
            return 0.0;
        }
        let (idle, total) = (q(idle), q(kernel) + q(user));
        let mut antes = ANTES.lock().unwrap_or_else(|e| e.into_inner());
        let (i0, t0) = *antes;
        *antes = (idle, total);
        if t0 == 0 || total <= t0 {
            return 0.0;
        }
        (100.0 * (1.0 - (idle - i0) as f64 / (total - t0) as f64)).clamp(0.0, 100.0)
    }

    fn gpu() -> Option<Gpu> {
        const SIN_VENTANA: u32 = 0x0800_0000;
        let out = std::process::Command::new("nvidia-smi")
            .args([
                "--query-gpu=utilization.gpu,temperature.gpu,clocks.gr,memory.used,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .creation_flags(SIN_VENTANA)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let v: Vec<u64> = text.lines().next()?.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        (v.len() == 5).then(|| Gpu {
            uso: v[0] as u32,
            temperatura: v[1] as u32,
            reloj_mhz: v[2] as u32,
            vram_usada_mb: v[3],
            vram_total_mb: v[4],
        })
    }

    pub fn muestra() -> Muestra {
        let gb = 1024.0 * 1024.0 * 1024.0;
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: estructura con su tamaño puesto.
        let mem_ok = unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok();
        Muestra {
            cpu: cpu(),
            ram_usada_gb: if mem_ok { (m.ullTotalPhys - m.ullAvailPhys) as f64 / gb } else { 0.0 },
            ram_total_gb: if mem_ok { m.ullTotalPhys as f64 / gb } else { 0.0 },
            commit_usado_gb: if mem_ok { (m.ullTotalPageFile - m.ullAvailPageFile) as f64 / gb } else { 0.0 },
            commit_total_gb: if mem_ok { m.ullTotalPageFile as f64 / gb } else { 0.0 },
            gpu: gpu(),
        }
    }

    /// Vigila F8 mientras el juego está en marcha y muestra u oculta el panel.
    /// View + Menu pulsados a la vez en cualquier mando XInput (0..3).
    fn mando_f1() -> bool {
        use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
        (0..4).any(|i| {
            let mut estado = XINPUT_STATE::default();
            // SAFETY: solo lee el estado del mando en una estructura nuestra.
            let leido = unsafe { XInputGetState(i, &mut estado) };
            leido == 0 && estado.Gamepad.wButtons.0 & 0x0030 == 0x0030 // START | BACK
        })
    }

    pub fn vigilar_teclas(app: tauri::AppHandle) {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        std::thread::spawn(move || {
            let (mut antes8, mut antes1) = (false, false);
            loop {
                // SAFETY: solo leen el estado de una tecla.
                let f8 = unsafe { GetAsyncKeyState(0x77 /* VK_F8 */) } as u16 & 0x8000 != 0;
                // F1, o en el mando View + Menu (Select + Start) a la vez.
                let f1 = unsafe { GetAsyncKeyState(0x70 /* VK_F1 */) } as u16 & 0x8000 != 0 || mando_f1();
                let juego = super::JUEGO.load(std::sync::atomic::Ordering::Relaxed);
                if f8 && !antes8 && juego {
                    let visible = !super::VISIBLE.load(std::sync::atomic::Ordering::Relaxed);
                    super::mostrar(&app, visible);
                }
                if f1 && !antes1 && juego {
                    let visible = !super::MENU_VISIBLE.load(std::sync::atomic::Ordering::Relaxed);
                    super::mostrar_menu(&app, visible);
                }
                (antes8, antes1) = (f8, f1);
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        });
    }
}

static JUEGO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static VISIBLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const ETIQUETA: &str = "metricas";

/// Muestra u oculta la ventana transparente del panel (encima de todo, sin ratón, sin barra de tareas).
fn mostrar(app: &tauri::AppHandle, visible: bool) {
    use tauri::Manager;
    VISIBLE.store(visible, std::sync::atomic::Ordering::Relaxed);
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = app2.get_webview_window(ETIQUETA) {
            let _ = if visible { w.show() } else { w.hide() };
            return;
        }
        if !visible {
            return;
        }
        let Ok(Some(monitor)) = app2.primary_monitor() else { return };
        let (size, pos, scale) = (monitor.size(), monitor.position(), monitor.scale_factor());
        let built = tauri::WebviewWindowBuilder::new(&app2, ETIQUETA, tauri::WebviewUrl::App("index.html#metricas".into()))
            .title("TodoVice 67 - Métricas")
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false)
            .resizable(false)
            .position(f64::from(pos.x) / scale, f64::from(pos.y) / scale)
            .inner_size(f64::from(size.width) / scale, f64::from(size.height) / scale)
            .build();
        if let Ok(w) = built {
            let _ = w.set_ignore_cursor_events(true);
        }
    });
}

static MENU_VISIBLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const MENU: &str = "menu-f1";

/// Menú F1 con el estilo del lanzador: ventana transparente encima del juego, con el foco mientras está abierta.
/// La ventana del juego que tenía el foco al abrir F1: se le devuelve al cerrarlo
/// (si no, el juego se queda sin foco y parece colgado) y recibe el Alt+F4.
static VENTANA_JUEGO: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(windows)]
fn guardar_foco_juego() {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: solo lee qué ventana tiene el foco.
    let h = unsafe { GetForegroundWindow() };
    if !h.0.is_null() {
        VENTANA_JUEGO.store(h.0 as isize, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(windows)]
fn devolver_foco_juego(cerrar: bool) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW, SetForegroundWindow, WM_CLOSE};
    let h = VENTANA_JUEGO.load(std::sync::atomic::Ordering::Relaxed);
    if h == 0 {
        return;
    }
    let hwnd = HWND(h as *mut std::ffi::c_void);
    // SAFETY: la ventana se comprueba antes; solo se le da el foco o se le pide cerrarse.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return;
        }
        if cerrar {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        } else {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(not(windows))]
fn guardar_foco_juego() {}
#[cfg(not(windows))]
fn devolver_foco_juego(_cerrar: bool) {}

/// El panel F8 vuelve a quedar encima de todo (abrir y cerrar F1, o devolver el foco
/// al juego, lo dejaba detrás de la ventana del juego).
fn subir_metricas(app: &tauri::AppHandle) {
    use tauri::Manager;
    if !VISIBLE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Some(m) = app.get_webview_window(ETIQUETA) {
        let _ = m.set_always_on_top(false);
        let _ = m.set_always_on_top(true);
        let _ = m.show();
        let _ = m.set_ignore_cursor_events(true);
    }
}

fn mostrar_menu(app: &tauri::AppHandle, visible: bool) {
    // El núcleo deja de pasar el mando al juego mientras existe esta marca.
    let marca = std::env::temp_dir().join("TodoVice67-F1.open");
    if visible { let _ = std::fs::write(&marca, b"1"); } else { let _ = std::fs::remove_file(&marca); }
    use tauri::Manager;
    let antes = MENU_VISIBLE.swap(visible, std::sync::atomic::Ordering::Relaxed);
    if visible && !antes {
        guardar_foco_juego();
    }
    let app2 = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = app2.get_webview_window(MENU) {
            if visible {
                let _ = w.show();
                let _ = w.set_focus();
            } else {
                let _ = w.hide();
                devolver_foco_juego(false);
                soltar_teclas_pendientes();
            }
            subir_metricas(&app2);
            return;
        }
        if !visible {
            return;
        }
        let Ok(Some(monitor)) = app2.primary_monitor() else { return };
        let (size, pos, scale) = (monitor.size(), monitor.position(), monitor.scale_factor());
        if let Ok(w) = tauri::WebviewWindowBuilder::new(&app2, MENU, tauri::WebviewUrl::App("index.html#f1".into()))
            .title("TodoVice 67 - F1")
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .position(f64::from(pos.x) / scale, f64::from(pos.y) / scale)
            .inner_size(f64::from(size.width) / scale, f64::from(size.height) / scale)
            .build()
        {
            // Alt+F4 con F1 abierto: no se destruye el menú; se oculta y se cierra el juego,
            // que es lo que quiere quien pulsa Alt+F4.
            let app3 = app2.clone();
            w.on_window_event(move |e| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                    api.prevent_close();
                    MENU_VISIBLE.store(false, std::sync::atomic::Ordering::Relaxed);
                    if let Some(w) = app3.get_webview_window(MENU) {
                        let _ = w.hide();
                    }
                    devolver_foco_juego(true);
                }
            });
            let _ = w.set_focus();
            subir_metricas(&app2);
        }
    });
}

/// El menú F1 se cierra desde dentro (botón, Esc o F1).
#[tauri::command]
pub fn menu_f1(app: tauri::AppHandle, visible: bool) {
    mostrar_menu(&app, visible);
}

/// El lanzador avisa de si el juego está en marcha: F8 solo funciona entonces, y al cerrar el juego se quita el panel.
#[tauri::command]
pub fn metricas_juego(app: tauri::AppHandle, activo: bool) {
    JUEGO.store(activo, std::sync::atomic::Ordering::Relaxed);
    // Al empezar o acabar una partida no puede quedar puesta la marca de F1 (el mando no llegaría al juego).
    if !MENU_VISIBLE.load(std::sync::atomic::Ordering::Relaxed) { let _ = std::fs::remove_file(std::env::temp_dir().join("TodoVice67-F1.open")); }
    if !activo && VISIBLE.load(std::sync::atomic::Ordering::Relaxed) {
        mostrar(&app, false);
    }
    if !activo && MENU_VISIBLE.load(std::sync::atomic::Ordering::Relaxed) {
        mostrar_menu(&app, false);
    }
}

#[tauri::command]
pub async fn metricas_muestra() -> Muestra {
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(win::muestra).await.unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        Muestra::default()
    }
}

pub fn vigilar_teclas(app: &tauri::AppHandle) {
    #[cfg(windows)]
    win::vigilar_teclas(app.clone());
    #[cfg(not(windows))]
    let _ = app;
}

/// TodoVice 67: nuestra compilación de FSR 4 (y frame gen x4) está junto al núcleo
/// (`fsr4\\TODOVICE-FSR4.txt`); el lanzador pone "FSR 4" o "FSR 3.1" según esto.
#[tauri::command]
pub fn fsr4_listo(larp_exe: std::path::PathBuf) -> bool {
    larp_exe.parent().is_some_and(|dir| dir.join("fsr4").join("TODOVICE-FSR4.txt").is_file())
}

/// TodoVice 67: trucos del menú F1. Añade la orden (una por línea) a `%TEMP%\\TodoVice67-trucos.txt`;
/// el núcleo (larp-hle/trucos.rs) la lee y borra el archivo.
#[tauri::command]
pub fn enviar_truco(cmd: String) -> Result<(), String> {
    use std::io::Write;
    let linea = cmd.trim().replace(['\r', '\n'], "");
    if linea.is_empty() {
        return Err("orden vacía".into());
    }
    // Dinero y armas: atajos de ViceMenu (F14/F15, puestos por INSTALAR-TRUCOS en ViceMenu.ini).
    // ViceMenu solo lee sus atajos con el juego delante: con el F1 abierto se guardan
    // y se pulsan al cerrarlo, cuando el juego vuelve a tener el foco.
    if linea.starts_with("armas") {
        return tecla_para_juego(0x7D); // F14 = Give every weapon
    }
    if linea.starts_with("dinero") {
        return tecla_para_juego(0x7E); // F15 = Add cash (story cheat)
    }
    // Invencible y vehículo: el mod Lua `todovice` de ViceMenu lee mods\scripts\todovice\orden.txt.
    let dir = std::env::current_exe().map_err(|e| e.to_string())?
        .parent().ok_or("sin carpeta")?.join("mods").join("scripts").join("todovice");
    if !dir.join("main.lua").exists() {
        return Err("Faltan los trucos: ejecuta CMD\\INSTALAR-TRUCOS.cmd".into());
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("orden.txt")).map_err(|e| e.to_string())?;
    writeln!(f, "{linea}").map_err(|e| e.to_string())
}

static TECLAS_PENDIENTES: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());

fn tecla_para_juego(vk: u16) -> Result<(), String> {
    if MENU_VISIBLE.load(std::sync::atomic::Ordering::Relaxed) {
        if let Ok(mut v) = TECLAS_PENDIENTES.lock() { if !v.contains(&vk) { v.push(vk) } }
        return Ok(());
    }
    pulsar_tecla(vk)
}

/// Pulsa las teclas guardadas mientras el F1 estaba abierto, ya con el juego delante.
fn soltar_teclas_pendientes() {
    let teclas: Vec<u16> = TECLAS_PENDIENTES.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
    if teclas.is_empty() { return }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        for vk in teclas {
            let _ = pulsar_tecla(vk);
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
}

#[cfg(windows)]
fn pulsar_tecla(vk: u16) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let tecla = |arriba: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: 0, dwFlags: if arriba { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    };
    let abajo = [tecla(false)];
    let suelta = [tecla(true)];
    // SAFETY: entradas de teclado bien formadas.
    unsafe {
        if SendInput(&abajo, std::mem::size_of::<INPUT>() as i32) != 1 { return Err("SendInput falló".into()); }
        std::thread::sleep(std::time::Duration::from_millis(80));
        SendInput(&suelta, std::mem::size_of::<INPUT>() as i32);
    }
    Ok(())
}
#[cfg(not(windows))]
fn pulsar_tecla(_vk: u16) -> Result<(), String> { Err("solo Windows".into()) }

static FORZADO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Abre el panel F8 mientras el driver compila FSR 4 (el juego no se pinta y parece colgado)
/// y lo vuelve a cerrar al terminar, si lo abrió esto.
#[tauri::command]
pub fn metricas_aviso(app: tauri::AppHandle, visible: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    if visible && !VISIBLE.load(Relaxed) {
        FORZADO.store(true, Relaxed);
        mostrar(&app, true);
    } else if !visible && FORZADO.swap(false, Relaxed) {
        mostrar(&app, false);
    }
}
